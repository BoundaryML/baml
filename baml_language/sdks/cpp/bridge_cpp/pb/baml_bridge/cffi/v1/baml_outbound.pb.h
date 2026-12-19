#ifndef baml_5fbridge_2fcffi_2fv1_2fbaml_5foutbound_2eproto_2epb_2eh
#define baml_5fbridge_2fcffi_2fv1_2fbaml_5foutbound_2eproto_2epb_2eh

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
#include "baml_bridge/cffi/v1/baml_handle.pb.h"
#include "baml_bridge/cffi/v1/baml_type.pb.h"

#include "google/protobuf/port_def.inc"

#define PROTOBUF_INTERNAL_EXPORT_baml_5fbridge_2fcffi_2fv1_2fbaml_5foutbound_2eproto

namespace google {
namespace protobuf {
namespace internal {
template <typename T>
::absl::string_view GetAnyMessageName();
}
}
}

struct TableStruct_baml_5fbridge_2fcffi_2fv1_2fbaml_5foutbound_2eproto {
  static const ::uint32_t offsets[];
};
namespace baml_bridge {
namespace cffi {
namespace v1 {
enum MediaTypeEnum : int;
extern const uint32_t MediaTypeEnum_internal_data_[];
class BamlLiteralValue;
struct BamlLiteralValueDefaultTypeInternal;
extern BamlLiteralValueDefaultTypeInternal _BamlLiteralValue_default_instance_;
extern const ::google::protobuf::internal::ClassDataLite<37> BamlLiteralValue_class_data_;
class BamlOutboundError;
struct BamlOutboundErrorDefaultTypeInternal;
extern BamlOutboundErrorDefaultTypeInternal _BamlOutboundError_default_instance_;
extern const ::google::protobuf::internal::ClassDataLite<38> BamlOutboundError_class_data_;
class BamlOutboundHandle;
struct BamlOutboundHandleDefaultTypeInternal;
extern BamlOutboundHandleDefaultTypeInternal _BamlOutboundHandle_default_instance_;
extern const ::google::protobuf::internal::ClassDataLite<39> BamlOutboundHandle_class_data_;
class BamlOutboundMapEntry;
struct BamlOutboundMapEntryDefaultTypeInternal;
extern BamlOutboundMapEntryDefaultTypeInternal _BamlOutboundMapEntry_default_instance_;
extern const ::google::protobuf::internal::ClassDataLite<41> BamlOutboundMapEntry_class_data_;
class BamlOutboundPanic;
struct BamlOutboundPanicDefaultTypeInternal;
extern BamlOutboundPanicDefaultTypeInternal _BamlOutboundPanic_default_instance_;
extern const ::google::protobuf::internal::ClassDataLite<38> BamlOutboundPanic_class_data_;
class BamlOutboundResult;
struct BamlOutboundResultDefaultTypeInternal;
extern BamlOutboundResultDefaultTypeInternal _BamlOutboundResult_default_instance_;
extern const ::google::protobuf::internal::ClassDataLite<39> BamlOutboundResult_class_data_;
class BamlOutboundValue;
struct BamlOutboundValueDefaultTypeInternal;
extern BamlOutboundValueDefaultTypeInternal _BamlOutboundValue_default_instance_;
extern const ::google::protobuf::internal::ClassDataLite<38> BamlOutboundValue_class_data_;
class BamlToHostArg;
struct BamlToHostArgDefaultTypeInternal;
extern BamlToHostArgDefaultTypeInternal _BamlToHostArg_default_instance_;
extern const ::google::protobuf::internal::ClassDataLite<34> BamlToHostArg_class_data_;
class BamlToHostCall;
struct BamlToHostCallDefaultTypeInternal;
extern BamlToHostCallDefaultTypeInternal _BamlToHostCall_default_instance_;
extern const ::google::protobuf::internal::ClassDataLite<35> BamlToHostCall_class_data_;
class BamlValueClass;
struct BamlValueClassDefaultTypeInternal;
extern BamlValueClassDefaultTypeInternal _BamlValueClass_default_instance_;
extern const ::google::protobuf::internal::ClassDataLite<35> BamlValueClass_class_data_;
class BamlValueEnum;
struct BamlValueEnumDefaultTypeInternal;
extern BamlValueEnumDefaultTypeInternal _BamlValueEnum_default_instance_;
extern const ::google::protobuf::internal::ClassDataLite<34> BamlValueEnum_class_data_;
class BamlValueList;
struct BamlValueListDefaultTypeInternal;
extern BamlValueListDefaultTypeInternal _BamlValueList_default_instance_;
extern const ::google::protobuf::internal::ClassDataLite<34> BamlValueList_class_data_;
class BamlValueMap;
struct BamlValueMapDefaultTypeInternal;
extern BamlValueMapDefaultTypeInternal _BamlValueMap_default_instance_;
extern const ::google::protobuf::internal::ClassDataLite<33> BamlValueMap_class_data_;
class BamlValueMedia;
struct BamlValueMediaDefaultTypeInternal;
extern BamlValueMediaDefaultTypeInternal _BamlValueMedia_default_instance_;
extern const ::google::protobuf::internal::ClassDataLite<35> BamlValueMedia_class_data_;
class BamlValueMediaFileContent;
struct BamlValueMediaFileContentDefaultTypeInternal;
extern BamlValueMediaFileContentDefaultTypeInternal _BamlValueMediaFileContent_default_instance_;
extern const ::google::protobuf::internal::ClassDataLite<46> BamlValueMediaFileContent_class_data_;
class BamlValueNull;
struct BamlValueNullDefaultTypeInternal;
extern BamlValueNullDefaultTypeInternal _BamlValueNull_default_instance_;
extern const ::google::protobuf::internal::ClassDataLite<34> BamlValueNull_class_data_;
class BamlValuePromptAst;
struct BamlValuePromptAstDefaultTypeInternal;
extern BamlValuePromptAstDefaultTypeInternal _BamlValuePromptAst_default_instance_;
extern const ::google::protobuf::internal::ClassDataLite<39> BamlValuePromptAst_class_data_;
class BamlValuePromptAstMessage;
struct BamlValuePromptAstMessageDefaultTypeInternal;
extern BamlValuePromptAstMessageDefaultTypeInternal _BamlValuePromptAstMessage_default_instance_;
extern const ::google::protobuf::internal::ClassDataLite<46> BamlValuePromptAstMessage_class_data_;
class BamlValuePromptAstMultiple;
struct BamlValuePromptAstMultipleDefaultTypeInternal;
extern BamlValuePromptAstMultipleDefaultTypeInternal _BamlValuePromptAstMultiple_default_instance_;
extern const ::google::protobuf::internal::ClassDataLite<47> BamlValuePromptAstMultiple_class_data_;
class BamlValuePromptAstSimple;
struct BamlValuePromptAstSimpleDefaultTypeInternal;
extern BamlValuePromptAstSimpleDefaultTypeInternal _BamlValuePromptAstSimple_default_instance_;
extern const ::google::protobuf::internal::ClassDataLite<45> BamlValuePromptAstSimple_class_data_;
class BamlValuePromptAstSimpleMultiple;
struct BamlValuePromptAstSimpleMultipleDefaultTypeInternal;
extern BamlValuePromptAstSimpleMultipleDefaultTypeInternal _BamlValuePromptAstSimpleMultiple_default_instance_;
extern const ::google::protobuf::internal::ClassDataLite<53> BamlValuePromptAstSimpleMultiple_class_data_;
class BamlValueTuple;
struct BamlValueTupleDefaultTypeInternal;
extern BamlValueTupleDefaultTypeInternal _BamlValueTuple_default_instance_;
extern const ::google::protobuf::internal::ClassDataLite<35> BamlValueTuple_class_data_;
class BamlValueUnionVariant;
struct BamlValueUnionVariantDefaultTypeInternal;
extern BamlValueUnionVariantDefaultTypeInternal _BamlValueUnionVariant_default_instance_;
extern const ::google::protobuf::internal::ClassDataLite<42> BamlValueUnionVariant_class_data_;
class HostInvocation;
struct HostInvocationDefaultTypeInternal;
extern HostInvocationDefaultTypeInternal _HostInvocation_default_instance_;
extern const ::google::protobuf::internal::ClassDataLite<35> HostInvocation_class_data_;
}
}
}
namespace google {
namespace protobuf {
template <>
internal::EnumTraitsT<::baml_bridge::cffi::v1::MediaTypeEnum_internal_data_>
    internal::EnumTraitsImpl::value<::baml_bridge::cffi::v1::MediaTypeEnum>;
}
}

namespace baml_bridge {
namespace cffi {
namespace v1 {
enum MediaTypeEnum : int {
  MEDIA_TYPE_UNSPECIFIED = 0,
  IMAGE = 1,
  AUDIO = 2,
  PDF = 3,
  VIDEO = 4,
  MediaTypeEnum_INT_MIN_SENTINEL_DO_NOT_USE_ =
      ::std::numeric_limits<::int32_t>::min(),
  MediaTypeEnum_INT_MAX_SENTINEL_DO_NOT_USE_ =
      ::std::numeric_limits<::int32_t>::max(),
};

extern const uint32_t MediaTypeEnum_internal_data_[];
inline constexpr MediaTypeEnum MediaTypeEnum_MIN =
    static_cast<MediaTypeEnum>(0);
inline constexpr MediaTypeEnum MediaTypeEnum_MAX =
    static_cast<MediaTypeEnum>(4);
inline bool MediaTypeEnum_IsValid(int value) {
  return 0 <= value && value <= 4;
}
inline constexpr int MediaTypeEnum_ARRAYSIZE = 4 + 1;
const ::std::string& MediaTypeEnum_Name(MediaTypeEnum value);
template <typename T>
const ::std::string& MediaTypeEnum_Name(T value) {
  static_assert(::std::is_same<T, MediaTypeEnum>::value ||
                    ::std::is_integral<T>::value,
                "Incorrect type passed to MediaTypeEnum_Name().");
  return MediaTypeEnum_Name(static_cast<MediaTypeEnum>(value));
}
bool MediaTypeEnum_Parse(
    ::absl::string_view name, MediaTypeEnum* PROTOBUF_NONNULL value);

class BamlValueNull final : public ::google::protobuf::MessageLite
 {
 public:
  inline BamlValueNull() : BamlValueNull(nullptr) {}
  ~BamlValueNull() PROTOBUF_FINAL;

#if defined(PROTOBUF_CUSTOM_VTABLE)
  void operator delete(BamlValueNull* PROTOBUF_NONNULL msg, std::destroying_delete_t) {
    SharedDtor(*msg);
    ::google::protobuf::internal::SizedDelete(msg, sizeof(BamlValueNull));
  }
#endif

  template <typename = void>
  explicit PROTOBUF_CONSTEXPR BamlValueNull(::google::protobuf::internal::ConstantInitialized);

  inline BamlValueNull(const BamlValueNull& from) : BamlValueNull(nullptr, from) {}
  inline BamlValueNull(BamlValueNull&& from) noexcept
      : BamlValueNull(nullptr, ::std::move(from)) {}
  inline BamlValueNull& operator=(const BamlValueNull& from) {
    CopyFrom(from);
    return *this;
  }
  inline BamlValueNull& operator=(BamlValueNull&& from) noexcept {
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

  static const BamlValueNull& default_instance() {
    return *reinterpret_cast<const BamlValueNull*>(
        &_BamlValueNull_default_instance_);
  }
  static constexpr int kIndexInFileMessages = 5;
  friend void swap(BamlValueNull& a, BamlValueNull& b) { a.Swap(&b); }
  inline void Swap(BamlValueNull* PROTOBUF_NONNULL other) {
    if (other == this) return;
    if (::google::protobuf::internal::CanUseInternalSwap(GetArena(), other->GetArena())) {
      InternalSwap(other);
    } else {
      ::google::protobuf::internal::GenericSwap(this, other);
    }
  }
  void UnsafeArenaSwap(BamlValueNull* PROTOBUF_NONNULL other) {
    if (other == this) return;
    ABSL_DCHECK(GetArena() == other->GetArena());
    InternalSwap(other);
  }

  BamlValueNull* PROTOBUF_NONNULL New(::google::protobuf::Arena* PROTOBUF_NULLABLE arena = nullptr) const {
    return ::google::protobuf::MessageLite::DefaultConstruct<BamlValueNull>(arena);
  }
  void CopyFrom(const BamlValueNull& from);
  void MergeFrom(const BamlValueNull& from) { BamlValueNull::MergeImpl(*this, from); }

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
  void InternalSwap(BamlValueNull* PROTOBUF_NONNULL other);
 private:
  template <typename T>
  friend ::absl::string_view(::google::protobuf::internal::GetAnyMessageName)();
  static ::absl::string_view FullMessageName() { return "baml_bridge.cffi.v1.BamlValueNull"; }

 protected:
  explicit BamlValueNull(::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  BamlValueNull(::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const BamlValueNull& from);
  BamlValueNull(
      ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, BamlValueNull&& from) noexcept
      : BamlValueNull(arena) {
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
        const BamlValueNull& from_msg);
    ::google::protobuf::internal::CachedSize _cached_size_;
    PROTOBUF_TSAN_DECLARE_MEMBER
  };
  union { Impl_ _impl_; };
  friend struct ::TableStruct_baml_5fbridge_2fcffi_2fv1_2fbaml_5foutbound_2eproto;
};

extern const ::google::protobuf::internal::ClassDataLite<34> BamlValueNull_class_data_;

class BamlValueMediaFileContent final : public ::google::protobuf::MessageLite
 {
 public:
  inline BamlValueMediaFileContent() : BamlValueMediaFileContent(nullptr) {}
  ~BamlValueMediaFileContent() PROTOBUF_FINAL;

#if defined(PROTOBUF_CUSTOM_VTABLE)
  void operator delete(BamlValueMediaFileContent* PROTOBUF_NONNULL msg, std::destroying_delete_t) {
    SharedDtor(*msg);
    ::google::protobuf::internal::SizedDelete(msg, sizeof(BamlValueMediaFileContent));
  }
#endif

  template <typename = void>
  explicit PROTOBUF_CONSTEXPR BamlValueMediaFileContent(::google::protobuf::internal::ConstantInitialized);

  inline BamlValueMediaFileContent(const BamlValueMediaFileContent& from) : BamlValueMediaFileContent(nullptr, from) {}
  inline BamlValueMediaFileContent(BamlValueMediaFileContent&& from) noexcept
      : BamlValueMediaFileContent(nullptr, ::std::move(from)) {}
  inline BamlValueMediaFileContent& operator=(const BamlValueMediaFileContent& from) {
    CopyFrom(from);
    return *this;
  }
  inline BamlValueMediaFileContent& operator=(BamlValueMediaFileContent&& from) noexcept {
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

  static const BamlValueMediaFileContent& default_instance() {
    return *reinterpret_cast<const BamlValueMediaFileContent*>(
        &_BamlValueMediaFileContent_default_instance_);
  }
  static constexpr int kIndexInFileMessages = 14;
  friend void swap(BamlValueMediaFileContent& a, BamlValueMediaFileContent& b) { a.Swap(&b); }
  inline void Swap(BamlValueMediaFileContent* PROTOBUF_NONNULL other) {
    if (other == this) return;
    if (::google::protobuf::internal::CanUseInternalSwap(GetArena(), other->GetArena())) {
      InternalSwap(other);
    } else {
      ::google::protobuf::internal::GenericSwap(this, other);
    }
  }
  void UnsafeArenaSwap(BamlValueMediaFileContent* PROTOBUF_NONNULL other) {
    if (other == this) return;
    ABSL_DCHECK(GetArena() == other->GetArena());
    InternalSwap(other);
  }

  BamlValueMediaFileContent* PROTOBUF_NONNULL New(::google::protobuf::Arena* PROTOBUF_NULLABLE arena = nullptr) const {
    return ::google::protobuf::MessageLite::DefaultConstruct<BamlValueMediaFileContent>(arena);
  }
  void CopyFrom(const BamlValueMediaFileContent& from);
  void MergeFrom(const BamlValueMediaFileContent& from) { BamlValueMediaFileContent::MergeImpl(*this, from); }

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
  void InternalSwap(BamlValueMediaFileContent* PROTOBUF_NONNULL other);
 private:
  template <typename T>
  friend ::absl::string_view(::google::protobuf::internal::GetAnyMessageName)();
  static ::absl::string_view FullMessageName() { return "baml_bridge.cffi.v1.BamlValueMediaFileContent"; }

 protected:
  explicit BamlValueMediaFileContent(::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  BamlValueMediaFileContent(::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const BamlValueMediaFileContent& from);
  BamlValueMediaFileContent(
      ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, BamlValueMediaFileContent&& from) noexcept
      : BamlValueMediaFileContent(arena) {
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
    kBase64FieldNumber = 2,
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
  void clear_base64() ;
  const ::std::string& base64() const;
  template <typename Arg_ = const ::std::string&, typename... Args_>
  void set_base64(Arg_&& arg, Args_... args);
  ::std::string* PROTOBUF_NONNULL mutable_base64();
  [[nodiscard]] ::std::string* PROTOBUF_NULLABLE release_base64();
  void set_allocated_base64(::std::string* PROTOBUF_NULLABLE value);

  private:
  const ::std::string& _internal_base64() const;
  PROTOBUF_ALWAYS_INLINE void _internal_set_base64(const ::std::string& value);
  ::std::string* PROTOBUF_NONNULL _internal_mutable_base64();

  public:
 private:
  class _Internal;
  friend class ::google::protobuf::internal::TcParser;
  static const ::google::protobuf::internal::TcParseTable<1, 2,
                                   0, 64,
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
        const BamlValueMediaFileContent& from_msg);
    ::google::protobuf::internal::HasBits<1> _has_bits_;
    ::google::protobuf::internal::CachedSize _cached_size_;
    ::google::protobuf::internal::ArenaStringPtr name_;
    ::google::protobuf::internal::ArenaStringPtr base64_;
    PROTOBUF_TSAN_DECLARE_MEMBER
  };
  union { Impl_ _impl_; };
  friend struct ::TableStruct_baml_5fbridge_2fcffi_2fv1_2fbaml_5foutbound_2eproto;
};

extern const ::google::protobuf::internal::ClassDataLite<46> BamlValueMediaFileContent_class_data_;

class BamlValueEnum final : public ::google::protobuf::MessageLite
 {
 public:
  inline BamlValueEnum() : BamlValueEnum(nullptr) {}
  ~BamlValueEnum() PROTOBUF_FINAL;

#if defined(PROTOBUF_CUSTOM_VTABLE)
  void operator delete(BamlValueEnum* PROTOBUF_NONNULL msg, std::destroying_delete_t) {
    SharedDtor(*msg);
    ::google::protobuf::internal::SizedDelete(msg, sizeof(BamlValueEnum));
  }
#endif

  template <typename = void>
  explicit PROTOBUF_CONSTEXPR BamlValueEnum(::google::protobuf::internal::ConstantInitialized);

  inline BamlValueEnum(const BamlValueEnum& from) : BamlValueEnum(nullptr, from) {}
  inline BamlValueEnum(BamlValueEnum&& from) noexcept
      : BamlValueEnum(nullptr, ::std::move(from)) {}
  inline BamlValueEnum& operator=(const BamlValueEnum& from) {
    CopyFrom(from);
    return *this;
  }
  inline BamlValueEnum& operator=(BamlValueEnum&& from) noexcept {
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

  static const BamlValueEnum& default_instance() {
    return *reinterpret_cast<const BamlValueEnum*>(
        &_BamlValueEnum_default_instance_);
  }
  static constexpr int kIndexInFileMessages = 11;
  friend void swap(BamlValueEnum& a, BamlValueEnum& b) { a.Swap(&b); }
  inline void Swap(BamlValueEnum* PROTOBUF_NONNULL other) {
    if (other == this) return;
    if (::google::protobuf::internal::CanUseInternalSwap(GetArena(), other->GetArena())) {
      InternalSwap(other);
    } else {
      ::google::protobuf::internal::GenericSwap(this, other);
    }
  }
  void UnsafeArenaSwap(BamlValueEnum* PROTOBUF_NONNULL other) {
    if (other == this) return;
    ABSL_DCHECK(GetArena() == other->GetArena());
    InternalSwap(other);
  }

  BamlValueEnum* PROTOBUF_NONNULL New(::google::protobuf::Arena* PROTOBUF_NULLABLE arena = nullptr) const {
    return ::google::protobuf::MessageLite::DefaultConstruct<BamlValueEnum>(arena);
  }
  void CopyFrom(const BamlValueEnum& from);
  void MergeFrom(const BamlValueEnum& from) { BamlValueEnum::MergeImpl(*this, from); }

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
  void InternalSwap(BamlValueEnum* PROTOBUF_NONNULL other);
 private:
  template <typename T>
  friend ::absl::string_view(::google::protobuf::internal::GetAnyMessageName)();
  static ::absl::string_view FullMessageName() { return "baml_bridge.cffi.v1.BamlValueEnum"; }

 protected:
  explicit BamlValueEnum(::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  BamlValueEnum(::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const BamlValueEnum& from);
  BamlValueEnum(
      ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, BamlValueEnum&& from) noexcept
      : BamlValueEnum(arena) {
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
    kIsDynamicFieldNumber = 3,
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
  void clear_is_dynamic() ;
  bool is_dynamic() const;
  void set_is_dynamic(bool value);

  private:
  bool _internal_is_dynamic() const;
  void _internal_set_is_dynamic(bool value);

  public:
 private:
  class _Internal;
  friend class ::google::protobuf::internal::TcParser;
  static const ::google::protobuf::internal::TcParseTable<2, 3,
                                   0, 51,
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
        const BamlValueEnum& from_msg);
    ::google::protobuf::internal::HasBits<1> _has_bits_;
    ::google::protobuf::internal::CachedSize _cached_size_;
    ::google::protobuf::internal::ArenaStringPtr name_;
    ::google::protobuf::internal::ArenaStringPtr value_;
    bool is_dynamic_;
    PROTOBUF_TSAN_DECLARE_MEMBER
  };
  union { Impl_ _impl_; };
  friend struct ::TableStruct_baml_5fbridge_2fcffi_2fv1_2fbaml_5foutbound_2eproto;
};

extern const ::google::protobuf::internal::ClassDataLite<34> BamlValueEnum_class_data_;

class BamlLiteralValue final : public ::google::protobuf::MessageLite
 {
 public:
  inline BamlLiteralValue() : BamlLiteralValue(nullptr) {}
  ~BamlLiteralValue() PROTOBUF_FINAL;

#if defined(PROTOBUF_CUSTOM_VTABLE)
  void operator delete(BamlLiteralValue* PROTOBUF_NONNULL msg, std::destroying_delete_t) {
    SharedDtor(*msg);
    ::google::protobuf::internal::SizedDelete(msg, sizeof(BamlLiteralValue));
  }
#endif

  template <typename = void>
  explicit PROTOBUF_CONSTEXPR BamlLiteralValue(::google::protobuf::internal::ConstantInitialized);

  inline BamlLiteralValue(const BamlLiteralValue& from) : BamlLiteralValue(nullptr, from) {}
  inline BamlLiteralValue(BamlLiteralValue&& from) noexcept
      : BamlLiteralValue(nullptr, ::std::move(from)) {}
  inline BamlLiteralValue& operator=(const BamlLiteralValue& from) {
    CopyFrom(from);
    return *this;
  }
  inline BamlLiteralValue& operator=(BamlLiteralValue&& from) noexcept {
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

  static const BamlLiteralValue& default_instance() {
    return *reinterpret_cast<const BamlLiteralValue*>(
        &_BamlLiteralValue_default_instance_);
  }
  enum LiteralCase {
    kStringValue = 1,
    kIntValue = 2,
    kBoolValue = 3,
    kBigintValue = 4,
    kFloatValue = 5,
    LITERAL_NOT_SET = 0,
  };
  static constexpr int kIndexInFileMessages = 23;
  friend void swap(BamlLiteralValue& a, BamlLiteralValue& b) { a.Swap(&b); }
  inline void Swap(BamlLiteralValue* PROTOBUF_NONNULL other) {
    if (other == this) return;
    if (::google::protobuf::internal::CanUseInternalSwap(GetArena(), other->GetArena())) {
      InternalSwap(other);
    } else {
      ::google::protobuf::internal::GenericSwap(this, other);
    }
  }
  void UnsafeArenaSwap(BamlLiteralValue* PROTOBUF_NONNULL other) {
    if (other == this) return;
    ABSL_DCHECK(GetArena() == other->GetArena());
    InternalSwap(other);
  }

  BamlLiteralValue* PROTOBUF_NONNULL New(::google::protobuf::Arena* PROTOBUF_NULLABLE arena = nullptr) const {
    return ::google::protobuf::MessageLite::DefaultConstruct<BamlLiteralValue>(arena);
  }
  void CopyFrom(const BamlLiteralValue& from);
  void MergeFrom(const BamlLiteralValue& from) { BamlLiteralValue::MergeImpl(*this, from); }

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
  void InternalSwap(BamlLiteralValue* PROTOBUF_NONNULL other);
 private:
  template <typename T>
  friend ::absl::string_view(::google::protobuf::internal::GetAnyMessageName)();
  static ::absl::string_view FullMessageName() { return "baml_bridge.cffi.v1.BamlLiteralValue"; }

 protected:
  explicit BamlLiteralValue(::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  BamlLiteralValue(::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const BamlLiteralValue& from);
  BamlLiteralValue(
      ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, BamlLiteralValue&& from) noexcept
      : BamlLiteralValue(arena) {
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
                                   0, 80,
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
        const BamlLiteralValue& from_msg);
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
  friend struct ::TableStruct_baml_5fbridge_2fcffi_2fv1_2fbaml_5foutbound_2eproto;
};

extern const ::google::protobuf::internal::ClassDataLite<37> BamlLiteralValue_class_data_;

class BamlValueMedia final : public ::google::protobuf::MessageLite
 {
 public:
  inline BamlValueMedia() : BamlValueMedia(nullptr) {}
  ~BamlValueMedia() PROTOBUF_FINAL;

#if defined(PROTOBUF_CUSTOM_VTABLE)
  void operator delete(BamlValueMedia* PROTOBUF_NONNULL msg, std::destroying_delete_t) {
    SharedDtor(*msg);
    ::google::protobuf::internal::SizedDelete(msg, sizeof(BamlValueMedia));
  }
#endif

  template <typename = void>
  explicit PROTOBUF_CONSTEXPR BamlValueMedia(::google::protobuf::internal::ConstantInitialized);

  inline BamlValueMedia(const BamlValueMedia& from) : BamlValueMedia(nullptr, from) {}
  inline BamlValueMedia(BamlValueMedia&& from) noexcept
      : BamlValueMedia(nullptr, ::std::move(from)) {}
  inline BamlValueMedia& operator=(const BamlValueMedia& from) {
    CopyFrom(from);
    return *this;
  }
  inline BamlValueMedia& operator=(BamlValueMedia&& from) noexcept {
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

  static const BamlValueMedia& default_instance() {
    return *reinterpret_cast<const BamlValueMedia*>(
        &_BamlValueMedia_default_instance_);
  }
  enum ValueCase {
    kUrl = 3,
    kBase64 = 4,
    kFileContent = 6,
    VALUE_NOT_SET = 0,
  };
  static constexpr int kIndexInFileMessages = 13;
  friend void swap(BamlValueMedia& a, BamlValueMedia& b) { a.Swap(&b); }
  inline void Swap(BamlValueMedia* PROTOBUF_NONNULL other) {
    if (other == this) return;
    if (::google::protobuf::internal::CanUseInternalSwap(GetArena(), other->GetArena())) {
      InternalSwap(other);
    } else {
      ::google::protobuf::internal::GenericSwap(this, other);
    }
  }
  void UnsafeArenaSwap(BamlValueMedia* PROTOBUF_NONNULL other) {
    if (other == this) return;
    ABSL_DCHECK(GetArena() == other->GetArena());
    InternalSwap(other);
  }

  BamlValueMedia* PROTOBUF_NONNULL New(::google::protobuf::Arena* PROTOBUF_NULLABLE arena = nullptr) const {
    return ::google::protobuf::MessageLite::DefaultConstruct<BamlValueMedia>(arena);
  }
  void CopyFrom(const BamlValueMedia& from);
  void MergeFrom(const BamlValueMedia& from) { BamlValueMedia::MergeImpl(*this, from); }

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
  void InternalSwap(BamlValueMedia* PROTOBUF_NONNULL other);
 private:
  template <typename T>
  friend ::absl::string_view(::google::protobuf::internal::GetAnyMessageName)();
  static ::absl::string_view FullMessageName() { return "baml_bridge.cffi.v1.BamlValueMedia"; }

 protected:
  explicit BamlValueMedia(::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  BamlValueMedia(::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const BamlValueMedia& from);
  BamlValueMedia(
      ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, BamlValueMedia&& from) noexcept
      : BamlValueMedia(arena) {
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
    kMimeTypeFieldNumber = 2,
    kMediaFieldNumber = 1,
    kUrlFieldNumber = 3,
    kBase64FieldNumber = 4,
    kFileContentFieldNumber = 6,
  };
  bool has_mime_type() const;
  void clear_mime_type() ;
  const ::std::string& mime_type() const;
  template <typename Arg_ = const ::std::string&, typename... Args_>
  void set_mime_type(Arg_&& arg, Args_... args);
  ::std::string* PROTOBUF_NONNULL mutable_mime_type();
  [[nodiscard]] ::std::string* PROTOBUF_NULLABLE release_mime_type();
  void set_allocated_mime_type(::std::string* PROTOBUF_NULLABLE value);

  private:
  const ::std::string& _internal_mime_type() const;
  PROTOBUF_ALWAYS_INLINE void _internal_set_mime_type(const ::std::string& value);
  ::std::string* PROTOBUF_NONNULL _internal_mutable_mime_type();

  public:
  void clear_media() ;
  ::baml_bridge::cffi::v1::MediaTypeEnum media() const;
  void set_media(::baml_bridge::cffi::v1::MediaTypeEnum value);

  private:
  ::baml_bridge::cffi::v1::MediaTypeEnum _internal_media() const;
  void _internal_set_media(::baml_bridge::cffi::v1::MediaTypeEnum value);

  public:
  bool has_url() const;
  void clear_url() ;
  const ::std::string& url() const;
  template <typename Arg_ = const ::std::string&, typename... Args_>
  void set_url(Arg_&& arg, Args_... args);
  ::std::string* PROTOBUF_NONNULL mutable_url();
  [[nodiscard]] ::std::string* PROTOBUF_NULLABLE release_url();
  void set_allocated_url(::std::string* PROTOBUF_NULLABLE value);

  private:
  const ::std::string& _internal_url() const;
  PROTOBUF_ALWAYS_INLINE void _internal_set_url(const ::std::string& value);
  ::std::string* PROTOBUF_NONNULL _internal_mutable_url();

  public:
  bool has_base64() const;
  void clear_base64() ;
  const ::std::string& base64() const;
  template <typename Arg_ = const ::std::string&, typename... Args_>
  void set_base64(Arg_&& arg, Args_... args);
  ::std::string* PROTOBUF_NONNULL mutable_base64();
  [[nodiscard]] ::std::string* PROTOBUF_NULLABLE release_base64();
  void set_allocated_base64(::std::string* PROTOBUF_NULLABLE value);

  private:
  const ::std::string& _internal_base64() const;
  PROTOBUF_ALWAYS_INLINE void _internal_set_base64(const ::std::string& value);
  ::std::string* PROTOBUF_NONNULL _internal_mutable_base64();

  public:
  bool has_file_content() const;
  private:
  bool _internal_has_file_content() const;

  public:
  void clear_file_content() ;
  const ::baml_bridge::cffi::v1::BamlValueMediaFileContent& file_content() const;
  [[nodiscard]] ::baml_bridge::cffi::v1::BamlValueMediaFileContent* PROTOBUF_NULLABLE release_file_content();
  ::baml_bridge::cffi::v1::BamlValueMediaFileContent* PROTOBUF_NONNULL mutable_file_content();
  void set_allocated_file_content(::baml_bridge::cffi::v1::BamlValueMediaFileContent* PROTOBUF_NULLABLE value);
  void unsafe_arena_set_allocated_file_content(::baml_bridge::cffi::v1::BamlValueMediaFileContent* PROTOBUF_NULLABLE value);
  ::baml_bridge::cffi::v1::BamlValueMediaFileContent* PROTOBUF_NULLABLE unsafe_arena_release_file_content();

  private:
  const ::baml_bridge::cffi::v1::BamlValueMediaFileContent& _internal_file_content() const;
  ::baml_bridge::cffi::v1::BamlValueMediaFileContent* PROTOBUF_NONNULL _internal_mutable_file_content();

  public:
  void clear_value();
  ValueCase value_case() const;
 private:
  class _Internal;
  void set_has_url();
  void set_has_base64();
  void set_has_file_content();
  inline bool has_value() const;
  inline void clear_has_value();
  friend class ::google::protobuf::internal::TcParser;
  static const ::google::protobuf::internal::TcParseTable<1, 5,
                                   1, 61,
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
        const BamlValueMedia& from_msg);
    ::google::protobuf::internal::HasBits<1> _has_bits_;
    ::google::protobuf::internal::CachedSize _cached_size_;
    ::google::protobuf::internal::ArenaStringPtr mime_type_;
    int media_;
    union ValueUnion {
      constexpr ValueUnion() : _constinit_{} {}
      ::google::protobuf::internal::ConstantInitialized _constinit_;
      ::google::protobuf::internal::ArenaStringPtr url_;
      ::google::protobuf::internal::ArenaStringPtr base64_;
      ::baml_bridge::cffi::v1::BamlValueMediaFileContent* PROTOBUF_NULLABLE file_content_;
    } value_;
    ::uint32_t _oneof_case_[1];
    PROTOBUF_TSAN_DECLARE_MEMBER
  };
  union { Impl_ _impl_; };
  friend struct ::TableStruct_baml_5fbridge_2fcffi_2fv1_2fbaml_5foutbound_2eproto;
};

extern const ::google::protobuf::internal::ClassDataLite<35> BamlValueMedia_class_data_;

class BamlValuePromptAstSimple final : public ::google::protobuf::MessageLite
 {
 public:
  inline BamlValuePromptAstSimple() : BamlValuePromptAstSimple(nullptr) {}
  ~BamlValuePromptAstSimple() PROTOBUF_FINAL;

#if defined(PROTOBUF_CUSTOM_VTABLE)
  void operator delete(BamlValuePromptAstSimple* PROTOBUF_NONNULL msg, std::destroying_delete_t) {
    SharedDtor(*msg);
    ::google::protobuf::internal::SizedDelete(msg, sizeof(BamlValuePromptAstSimple));
  }
#endif

  template <typename = void>
  explicit PROTOBUF_CONSTEXPR BamlValuePromptAstSimple(::google::protobuf::internal::ConstantInitialized);

  inline BamlValuePromptAstSimple(const BamlValuePromptAstSimple& from) : BamlValuePromptAstSimple(nullptr, from) {}
  inline BamlValuePromptAstSimple(BamlValuePromptAstSimple&& from) noexcept
      : BamlValuePromptAstSimple(nullptr, ::std::move(from)) {}
  inline BamlValuePromptAstSimple& operator=(const BamlValuePromptAstSimple& from) {
    CopyFrom(from);
    return *this;
  }
  inline BamlValuePromptAstSimple& operator=(BamlValuePromptAstSimple&& from) noexcept {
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

  static const BamlValuePromptAstSimple& default_instance() {
    return *reinterpret_cast<const BamlValuePromptAstSimple*>(
        &_BamlValuePromptAstSimple_default_instance_);
  }
  enum ValueCase {
    kString = 1,
    kMedia = 2,
    kMultiple = 3,
    VALUE_NOT_SET = 0,
  };
  static constexpr int kIndexInFileMessages = 18;
  friend void swap(BamlValuePromptAstSimple& a, BamlValuePromptAstSimple& b) { a.Swap(&b); }
  inline void Swap(BamlValuePromptAstSimple* PROTOBUF_NONNULL other) {
    if (other == this) return;
    if (::google::protobuf::internal::CanUseInternalSwap(GetArena(), other->GetArena())) {
      InternalSwap(other);
    } else {
      ::google::protobuf::internal::GenericSwap(this, other);
    }
  }
  void UnsafeArenaSwap(BamlValuePromptAstSimple* PROTOBUF_NONNULL other) {
    if (other == this) return;
    ABSL_DCHECK(GetArena() == other->GetArena());
    InternalSwap(other);
  }

  BamlValuePromptAstSimple* PROTOBUF_NONNULL New(::google::protobuf::Arena* PROTOBUF_NULLABLE arena = nullptr) const {
    return ::google::protobuf::MessageLite::DefaultConstruct<BamlValuePromptAstSimple>(arena);
  }
  void CopyFrom(const BamlValuePromptAstSimple& from);
  void MergeFrom(const BamlValuePromptAstSimple& from) { BamlValuePromptAstSimple::MergeImpl(*this, from); }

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
  void InternalSwap(BamlValuePromptAstSimple* PROTOBUF_NONNULL other);
 private:
  template <typename T>
  friend ::absl::string_view(::google::protobuf::internal::GetAnyMessageName)();
  static ::absl::string_view FullMessageName() { return "baml_bridge.cffi.v1.BamlValuePromptAstSimple"; }

 protected:
  explicit BamlValuePromptAstSimple(::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  BamlValuePromptAstSimple(::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const BamlValuePromptAstSimple& from);
  BamlValuePromptAstSimple(
      ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, BamlValuePromptAstSimple&& from) noexcept
      : BamlValuePromptAstSimple(arena) {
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
    kStringFieldNumber = 1,
    kMediaFieldNumber = 2,
    kMultipleFieldNumber = 3,
  };
  bool has_string() const;
  void clear_string() ;
  const ::std::string& string() const;
  template <typename Arg_ = const ::std::string&, typename... Args_>
  void set_string(Arg_&& arg, Args_... args);
  ::std::string* PROTOBUF_NONNULL mutable_string();
  [[nodiscard]] ::std::string* PROTOBUF_NULLABLE release_string();
  void set_allocated_string(::std::string* PROTOBUF_NULLABLE value);

  private:
  const ::std::string& _internal_string() const;
  PROTOBUF_ALWAYS_INLINE void _internal_set_string(const ::std::string& value);
  ::std::string* PROTOBUF_NONNULL _internal_mutable_string();

  public:
  bool has_media() const;
  private:
  bool _internal_has_media() const;

  public:
  void clear_media() ;
  const ::baml_bridge::cffi::v1::BamlValueMedia& media() const;
  [[nodiscard]] ::baml_bridge::cffi::v1::BamlValueMedia* PROTOBUF_NULLABLE release_media();
  ::baml_bridge::cffi::v1::BamlValueMedia* PROTOBUF_NONNULL mutable_media();
  void set_allocated_media(::baml_bridge::cffi::v1::BamlValueMedia* PROTOBUF_NULLABLE value);
  void unsafe_arena_set_allocated_media(::baml_bridge::cffi::v1::BamlValueMedia* PROTOBUF_NULLABLE value);
  ::baml_bridge::cffi::v1::BamlValueMedia* PROTOBUF_NULLABLE unsafe_arena_release_media();

  private:
  const ::baml_bridge::cffi::v1::BamlValueMedia& _internal_media() const;
  ::baml_bridge::cffi::v1::BamlValueMedia* PROTOBUF_NONNULL _internal_mutable_media();

  public:
  bool has_multiple() const;
  private:
  bool _internal_has_multiple() const;

  public:
  void clear_multiple() ;
  const ::baml_bridge::cffi::v1::BamlValuePromptAstSimpleMultiple& multiple() const;
  [[nodiscard]] ::baml_bridge::cffi::v1::BamlValuePromptAstSimpleMultiple* PROTOBUF_NULLABLE release_multiple();
  ::baml_bridge::cffi::v1::BamlValuePromptAstSimpleMultiple* PROTOBUF_NONNULL mutable_multiple();
  void set_allocated_multiple(::baml_bridge::cffi::v1::BamlValuePromptAstSimpleMultiple* PROTOBUF_NULLABLE value);
  void unsafe_arena_set_allocated_multiple(::baml_bridge::cffi::v1::BamlValuePromptAstSimpleMultiple* PROTOBUF_NULLABLE value);
  ::baml_bridge::cffi::v1::BamlValuePromptAstSimpleMultiple* PROTOBUF_NULLABLE unsafe_arena_release_multiple();

  private:
  const ::baml_bridge::cffi::v1::BamlValuePromptAstSimpleMultiple& _internal_multiple() const;
  ::baml_bridge::cffi::v1::BamlValuePromptAstSimpleMultiple* PROTOBUF_NONNULL _internal_mutable_multiple();

  public:
  void clear_value();
  ValueCase value_case() const;
 private:
  class _Internal;
  void set_has_string();
  void set_has_media();
  void set_has_multiple();
  inline bool has_value() const;
  inline void clear_has_value();
  friend class ::google::protobuf::internal::TcParser;
  static const ::google::protobuf::internal::TcParseTable<0, 3,
                                   2, 59,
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
        const BamlValuePromptAstSimple& from_msg);
    union ValueUnion {
      constexpr ValueUnion() : _constinit_{} {}
      ::google::protobuf::internal::ConstantInitialized _constinit_;
      ::google::protobuf::internal::ArenaStringPtr string_;
      ::baml_bridge::cffi::v1::BamlValueMedia* PROTOBUF_NULLABLE media_;
      ::baml_bridge::cffi::v1::BamlValuePromptAstSimpleMultiple* PROTOBUF_NULLABLE multiple_;
    } value_;
    ::google::protobuf::internal::CachedSize _cached_size_;
    ::uint32_t _oneof_case_[1];
    PROTOBUF_TSAN_DECLARE_MEMBER
  };
  union { Impl_ _impl_; };
  friend struct ::TableStruct_baml_5fbridge_2fcffi_2fv1_2fbaml_5foutbound_2eproto;
};

extern const ::google::protobuf::internal::ClassDataLite<45> BamlValuePromptAstSimple_class_data_;

class BamlValuePromptAstSimpleMultiple final : public ::google::protobuf::MessageLite
 {
 public:
  inline BamlValuePromptAstSimpleMultiple() : BamlValuePromptAstSimpleMultiple(nullptr) {}
  ~BamlValuePromptAstSimpleMultiple() PROTOBUF_FINAL;

#if defined(PROTOBUF_CUSTOM_VTABLE)
  void operator delete(BamlValuePromptAstSimpleMultiple* PROTOBUF_NONNULL msg, std::destroying_delete_t) {
    SharedDtor(*msg);
    ::google::protobuf::internal::SizedDelete(msg, sizeof(BamlValuePromptAstSimpleMultiple));
  }
#endif

  template <typename = void>
  explicit PROTOBUF_CONSTEXPR BamlValuePromptAstSimpleMultiple(::google::protobuf::internal::ConstantInitialized);

  inline BamlValuePromptAstSimpleMultiple(const BamlValuePromptAstSimpleMultiple& from) : BamlValuePromptAstSimpleMultiple(nullptr, from) {}
  inline BamlValuePromptAstSimpleMultiple(BamlValuePromptAstSimpleMultiple&& from) noexcept
      : BamlValuePromptAstSimpleMultiple(nullptr, ::std::move(from)) {}
  inline BamlValuePromptAstSimpleMultiple& operator=(const BamlValuePromptAstSimpleMultiple& from) {
    CopyFrom(from);
    return *this;
  }
  inline BamlValuePromptAstSimpleMultiple& operator=(BamlValuePromptAstSimpleMultiple&& from) noexcept {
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

  static const BamlValuePromptAstSimpleMultiple& default_instance() {
    return *reinterpret_cast<const BamlValuePromptAstSimpleMultiple*>(
        &_BamlValuePromptAstSimpleMultiple_default_instance_);
  }
  static constexpr int kIndexInFileMessages = 19;
  friend void swap(BamlValuePromptAstSimpleMultiple& a, BamlValuePromptAstSimpleMultiple& b) { a.Swap(&b); }
  inline void Swap(BamlValuePromptAstSimpleMultiple* PROTOBUF_NONNULL other) {
    if (other == this) return;
    if (::google::protobuf::internal::CanUseInternalSwap(GetArena(), other->GetArena())) {
      InternalSwap(other);
    } else {
      ::google::protobuf::internal::GenericSwap(this, other);
    }
  }
  void UnsafeArenaSwap(BamlValuePromptAstSimpleMultiple* PROTOBUF_NONNULL other) {
    if (other == this) return;
    ABSL_DCHECK(GetArena() == other->GetArena());
    InternalSwap(other);
  }

  BamlValuePromptAstSimpleMultiple* PROTOBUF_NONNULL New(::google::protobuf::Arena* PROTOBUF_NULLABLE arena = nullptr) const {
    return ::google::protobuf::MessageLite::DefaultConstruct<BamlValuePromptAstSimpleMultiple>(arena);
  }
  void CopyFrom(const BamlValuePromptAstSimpleMultiple& from);
  void MergeFrom(const BamlValuePromptAstSimpleMultiple& from) { BamlValuePromptAstSimpleMultiple::MergeImpl(*this, from); }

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
  void InternalSwap(BamlValuePromptAstSimpleMultiple* PROTOBUF_NONNULL other);
 private:
  template <typename T>
  friend ::absl::string_view(::google::protobuf::internal::GetAnyMessageName)();
  static ::absl::string_view FullMessageName() { return "baml_bridge.cffi.v1.BamlValuePromptAstSimpleMultiple"; }

 protected:
  explicit BamlValuePromptAstSimpleMultiple(::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  BamlValuePromptAstSimpleMultiple(::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const BamlValuePromptAstSimpleMultiple& from);
  BamlValuePromptAstSimpleMultiple(
      ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, BamlValuePromptAstSimpleMultiple&& from) noexcept
      : BamlValuePromptAstSimpleMultiple(arena) {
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
  ::baml_bridge::cffi::v1::BamlValuePromptAstSimple* PROTOBUF_NONNULL mutable_items(int index);
  ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlValuePromptAstSimple>* PROTOBUF_NONNULL mutable_items();

  private:
  const ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlValuePromptAstSimple>& _internal_items() const;
  ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlValuePromptAstSimple>* PROTOBUF_NONNULL _internal_mutable_items();
  public:
  const ::baml_bridge::cffi::v1::BamlValuePromptAstSimple& items(int index) const;
  ::baml_bridge::cffi::v1::BamlValuePromptAstSimple* PROTOBUF_NONNULL add_items();
  const ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlValuePromptAstSimple>& items() const;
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
        const BamlValuePromptAstSimpleMultiple& from_msg);
    ::google::protobuf::RepeatedPtrField< ::baml_bridge::cffi::v1::BamlValuePromptAstSimple > items_;
    ::google::protobuf::internal::CachedSize _cached_size_;
    PROTOBUF_TSAN_DECLARE_MEMBER
  };
  union { Impl_ _impl_; };
  friend struct ::TableStruct_baml_5fbridge_2fcffi_2fv1_2fbaml_5foutbound_2eproto;
};

extern const ::google::protobuf::internal::ClassDataLite<53> BamlValuePromptAstSimpleMultiple_class_data_;

class BamlOutboundHandle final : public ::google::protobuf::MessageLite
 {
 public:
  inline BamlOutboundHandle() : BamlOutboundHandle(nullptr) {}
  ~BamlOutboundHandle() PROTOBUF_FINAL;

#if defined(PROTOBUF_CUSTOM_VTABLE)
  void operator delete(BamlOutboundHandle* PROTOBUF_NONNULL msg, std::destroying_delete_t) {
    SharedDtor(*msg);
    ::google::protobuf::internal::SizedDelete(msg, sizeof(BamlOutboundHandle));
  }
#endif

  template <typename = void>
  explicit PROTOBUF_CONSTEXPR BamlOutboundHandle(::google::protobuf::internal::ConstantInitialized);

  inline BamlOutboundHandle(const BamlOutboundHandle& from) : BamlOutboundHandle(nullptr, from) {}
  inline BamlOutboundHandle(BamlOutboundHandle&& from) noexcept
      : BamlOutboundHandle(nullptr, ::std::move(from)) {}
  inline BamlOutboundHandle& operator=(const BamlOutboundHandle& from) {
    CopyFrom(from);
    return *this;
  }
  inline BamlOutboundHandle& operator=(BamlOutboundHandle&& from) noexcept {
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

  static const BamlOutboundHandle& default_instance() {
    return *reinterpret_cast<const BamlOutboundHandle*>(
        &_BamlOutboundHandle_default_instance_);
  }
  static constexpr int kIndexInFileMessages = 4;
  friend void swap(BamlOutboundHandle& a, BamlOutboundHandle& b) { a.Swap(&b); }
  inline void Swap(BamlOutboundHandle* PROTOBUF_NONNULL other) {
    if (other == this) return;
    if (::google::protobuf::internal::CanUseInternalSwap(GetArena(), other->GetArena())) {
      InternalSwap(other);
    } else {
      ::google::protobuf::internal::GenericSwap(this, other);
    }
  }
  void UnsafeArenaSwap(BamlOutboundHandle* PROTOBUF_NONNULL other) {
    if (other == this) return;
    ABSL_DCHECK(GetArena() == other->GetArena());
    InternalSwap(other);
  }

  BamlOutboundHandle* PROTOBUF_NONNULL New(::google::protobuf::Arena* PROTOBUF_NULLABLE arena = nullptr) const {
    return ::google::protobuf::MessageLite::DefaultConstruct<BamlOutboundHandle>(arena);
  }
  void CopyFrom(const BamlOutboundHandle& from);
  void MergeFrom(const BamlOutboundHandle& from) { BamlOutboundHandle::MergeImpl(*this, from); }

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
  void InternalSwap(BamlOutboundHandle* PROTOBUF_NONNULL other);
 private:
  template <typename T>
  friend ::absl::string_view(::google::protobuf::internal::GetAnyMessageName)();
  static ::absl::string_view FullMessageName() { return "baml_bridge.cffi.v1.BamlOutboundHandle"; }

 protected:
  explicit BamlOutboundHandle(::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  BamlOutboundHandle(::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const BamlOutboundHandle& from);
  BamlOutboundHandle(
      ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, BamlOutboundHandle&& from) noexcept
      : BamlOutboundHandle(arena) {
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
    kTyFieldNumber = 3,
    kKeyFieldNumber = 1,
    kPinFieldNumber = 4,
    kHandleTypeFieldNumber = 2,
  };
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
  void clear_key() ;
  ::uint64_t key() const;
  void set_key(::uint64_t value);

  private:
  ::uint64_t _internal_key() const;
  void _internal_set_key(::uint64_t value);

  public:
  void clear_pin() ;
  ::uint64_t pin() const;
  void set_pin(::uint64_t value);

  private:
  ::uint64_t _internal_pin() const;
  void _internal_set_pin(::uint64_t value);

  public:
  void clear_handle_type() ;
  ::baml_bridge::cffi::v1::BamlHandleType handle_type() const;
  void set_handle_type(::baml_bridge::cffi::v1::BamlHandleType value);

  private:
  ::baml_bridge::cffi::v1::BamlHandleType _internal_handle_type() const;
  void _internal_set_handle_type(::baml_bridge::cffi::v1::BamlHandleType value);

  public:
 private:
  class _Internal;
  friend class ::google::protobuf::internal::TcParser;
  static const ::google::protobuf::internal::TcParseTable<2, 4,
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
        const BamlOutboundHandle& from_msg);
    ::google::protobuf::internal::HasBits<1> _has_bits_;
    ::google::protobuf::internal::CachedSize _cached_size_;
    ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE ty_;
    ::uint64_t key_;
    ::uint64_t pin_;
    int handle_type_;
    PROTOBUF_TSAN_DECLARE_MEMBER
  };
  union { Impl_ _impl_; };
  friend struct ::TableStruct_baml_5fbridge_2fcffi_2fv1_2fbaml_5foutbound_2eproto;
};

extern const ::google::protobuf::internal::ClassDataLite<39> BamlOutboundHandle_class_data_;

class BamlValuePromptAstMessage final : public ::google::protobuf::MessageLite
 {
 public:
  inline BamlValuePromptAstMessage() : BamlValuePromptAstMessage(nullptr) {}
  ~BamlValuePromptAstMessage() PROTOBUF_FINAL;

#if defined(PROTOBUF_CUSTOM_VTABLE)
  void operator delete(BamlValuePromptAstMessage* PROTOBUF_NONNULL msg, std::destroying_delete_t) {
    SharedDtor(*msg);
    ::google::protobuf::internal::SizedDelete(msg, sizeof(BamlValuePromptAstMessage));
  }
#endif

  template <typename = void>
  explicit PROTOBUF_CONSTEXPR BamlValuePromptAstMessage(::google::protobuf::internal::ConstantInitialized);

  inline BamlValuePromptAstMessage(const BamlValuePromptAstMessage& from) : BamlValuePromptAstMessage(nullptr, from) {}
  inline BamlValuePromptAstMessage(BamlValuePromptAstMessage&& from) noexcept
      : BamlValuePromptAstMessage(nullptr, ::std::move(from)) {}
  inline BamlValuePromptAstMessage& operator=(const BamlValuePromptAstMessage& from) {
    CopyFrom(from);
    return *this;
  }
  inline BamlValuePromptAstMessage& operator=(BamlValuePromptAstMessage&& from) noexcept {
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

  static const BamlValuePromptAstMessage& default_instance() {
    return *reinterpret_cast<const BamlValuePromptAstMessage*>(
        &_BamlValuePromptAstMessage_default_instance_);
  }
  static constexpr int kIndexInFileMessages = 16;
  friend void swap(BamlValuePromptAstMessage& a, BamlValuePromptAstMessage& b) { a.Swap(&b); }
  inline void Swap(BamlValuePromptAstMessage* PROTOBUF_NONNULL other) {
    if (other == this) return;
    if (::google::protobuf::internal::CanUseInternalSwap(GetArena(), other->GetArena())) {
      InternalSwap(other);
    } else {
      ::google::protobuf::internal::GenericSwap(this, other);
    }
  }
  void UnsafeArenaSwap(BamlValuePromptAstMessage* PROTOBUF_NONNULL other) {
    if (other == this) return;
    ABSL_DCHECK(GetArena() == other->GetArena());
    InternalSwap(other);
  }

  BamlValuePromptAstMessage* PROTOBUF_NONNULL New(::google::protobuf::Arena* PROTOBUF_NULLABLE arena = nullptr) const {
    return ::google::protobuf::MessageLite::DefaultConstruct<BamlValuePromptAstMessage>(arena);
  }
  void CopyFrom(const BamlValuePromptAstMessage& from);
  void MergeFrom(const BamlValuePromptAstMessage& from) { BamlValuePromptAstMessage::MergeImpl(*this, from); }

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
  void InternalSwap(BamlValuePromptAstMessage* PROTOBUF_NONNULL other);
 private:
  template <typename T>
  friend ::absl::string_view(::google::protobuf::internal::GetAnyMessageName)();
  static ::absl::string_view FullMessageName() { return "baml_bridge.cffi.v1.BamlValuePromptAstMessage"; }

 protected:
  explicit BamlValuePromptAstMessage(::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  BamlValuePromptAstMessage(::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const BamlValuePromptAstMessage& from);
  BamlValuePromptAstMessage(
      ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, BamlValuePromptAstMessage&& from) noexcept
      : BamlValuePromptAstMessage(arena) {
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
    kRoleFieldNumber = 1,
    kMetadataAsJsonFieldNumber = 3,
    kContentFieldNumber = 2,
  };
  void clear_role() ;
  const ::std::string& role() const;
  template <typename Arg_ = const ::std::string&, typename... Args_>
  void set_role(Arg_&& arg, Args_... args);
  ::std::string* PROTOBUF_NONNULL mutable_role();
  [[nodiscard]] ::std::string* PROTOBUF_NULLABLE release_role();
  void set_allocated_role(::std::string* PROTOBUF_NULLABLE value);

  private:
  const ::std::string& _internal_role() const;
  PROTOBUF_ALWAYS_INLINE void _internal_set_role(const ::std::string& value);
  ::std::string* PROTOBUF_NONNULL _internal_mutable_role();

  public:
  void clear_metadata_as_json() ;
  const ::std::string& metadata_as_json() const;
  template <typename Arg_ = const ::std::string&, typename... Args_>
  void set_metadata_as_json(Arg_&& arg, Args_... args);
  ::std::string* PROTOBUF_NONNULL mutable_metadata_as_json();
  [[nodiscard]] ::std::string* PROTOBUF_NULLABLE release_metadata_as_json();
  void set_allocated_metadata_as_json(::std::string* PROTOBUF_NULLABLE value);

  private:
  const ::std::string& _internal_metadata_as_json() const;
  PROTOBUF_ALWAYS_INLINE void _internal_set_metadata_as_json(const ::std::string& value);
  ::std::string* PROTOBUF_NONNULL _internal_mutable_metadata_as_json();

  public:
  bool has_content() const;
  void clear_content() ;
  const ::baml_bridge::cffi::v1::BamlValuePromptAstSimple& content() const;
  [[nodiscard]] ::baml_bridge::cffi::v1::BamlValuePromptAstSimple* PROTOBUF_NULLABLE release_content();
  ::baml_bridge::cffi::v1::BamlValuePromptAstSimple* PROTOBUF_NONNULL mutable_content();
  void set_allocated_content(::baml_bridge::cffi::v1::BamlValuePromptAstSimple* PROTOBUF_NULLABLE value);
  void unsafe_arena_set_allocated_content(::baml_bridge::cffi::v1::BamlValuePromptAstSimple* PROTOBUF_NULLABLE value);
  ::baml_bridge::cffi::v1::BamlValuePromptAstSimple* PROTOBUF_NULLABLE unsafe_arena_release_content();

  private:
  const ::baml_bridge::cffi::v1::BamlValuePromptAstSimple& _internal_content() const;
  ::baml_bridge::cffi::v1::BamlValuePromptAstSimple* PROTOBUF_NONNULL _internal_mutable_content();

  public:
 private:
  class _Internal;
  friend class ::google::protobuf::internal::TcParser;
  static const ::google::protobuf::internal::TcParseTable<2, 3,
                                   1, 74,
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
        const BamlValuePromptAstMessage& from_msg);
    ::google::protobuf::internal::HasBits<1> _has_bits_;
    ::google::protobuf::internal::CachedSize _cached_size_;
    ::google::protobuf::internal::ArenaStringPtr role_;
    ::google::protobuf::internal::ArenaStringPtr metadata_as_json_;
    ::baml_bridge::cffi::v1::BamlValuePromptAstSimple* PROTOBUF_NULLABLE content_;
    PROTOBUF_TSAN_DECLARE_MEMBER
  };
  union { Impl_ _impl_; };
  friend struct ::TableStruct_baml_5fbridge_2fcffi_2fv1_2fbaml_5foutbound_2eproto;
};

extern const ::google::protobuf::internal::ClassDataLite<46> BamlValuePromptAstMessage_class_data_;

class BamlValuePromptAst final : public ::google::protobuf::MessageLite
 {
 public:
  inline BamlValuePromptAst() : BamlValuePromptAst(nullptr) {}
  ~BamlValuePromptAst() PROTOBUF_FINAL;

#if defined(PROTOBUF_CUSTOM_VTABLE)
  void operator delete(BamlValuePromptAst* PROTOBUF_NONNULL msg, std::destroying_delete_t) {
    SharedDtor(*msg);
    ::google::protobuf::internal::SizedDelete(msg, sizeof(BamlValuePromptAst));
  }
#endif

  template <typename = void>
  explicit PROTOBUF_CONSTEXPR BamlValuePromptAst(::google::protobuf::internal::ConstantInitialized);

  inline BamlValuePromptAst(const BamlValuePromptAst& from) : BamlValuePromptAst(nullptr, from) {}
  inline BamlValuePromptAst(BamlValuePromptAst&& from) noexcept
      : BamlValuePromptAst(nullptr, ::std::move(from)) {}
  inline BamlValuePromptAst& operator=(const BamlValuePromptAst& from) {
    CopyFrom(from);
    return *this;
  }
  inline BamlValuePromptAst& operator=(BamlValuePromptAst&& from) noexcept {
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

  static const BamlValuePromptAst& default_instance() {
    return *reinterpret_cast<const BamlValuePromptAst*>(
        &_BamlValuePromptAst_default_instance_);
  }
  enum ValueCase {
    kSimple = 1,
    kMessage = 2,
    kMultiple = 3,
    VALUE_NOT_SET = 0,
  };
  static constexpr int kIndexInFileMessages = 15;
  friend void swap(BamlValuePromptAst& a, BamlValuePromptAst& b) { a.Swap(&b); }
  inline void Swap(BamlValuePromptAst* PROTOBUF_NONNULL other) {
    if (other == this) return;
    if (::google::protobuf::internal::CanUseInternalSwap(GetArena(), other->GetArena())) {
      InternalSwap(other);
    } else {
      ::google::protobuf::internal::GenericSwap(this, other);
    }
  }
  void UnsafeArenaSwap(BamlValuePromptAst* PROTOBUF_NONNULL other) {
    if (other == this) return;
    ABSL_DCHECK(GetArena() == other->GetArena());
    InternalSwap(other);
  }

  BamlValuePromptAst* PROTOBUF_NONNULL New(::google::protobuf::Arena* PROTOBUF_NULLABLE arena = nullptr) const {
    return ::google::protobuf::MessageLite::DefaultConstruct<BamlValuePromptAst>(arena);
  }
  void CopyFrom(const BamlValuePromptAst& from);
  void MergeFrom(const BamlValuePromptAst& from) { BamlValuePromptAst::MergeImpl(*this, from); }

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
  void InternalSwap(BamlValuePromptAst* PROTOBUF_NONNULL other);
 private:
  template <typename T>
  friend ::absl::string_view(::google::protobuf::internal::GetAnyMessageName)();
  static ::absl::string_view FullMessageName() { return "baml_bridge.cffi.v1.BamlValuePromptAst"; }

 protected:
  explicit BamlValuePromptAst(::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  BamlValuePromptAst(::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const BamlValuePromptAst& from);
  BamlValuePromptAst(
      ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, BamlValuePromptAst&& from) noexcept
      : BamlValuePromptAst(arena) {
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
    kSimpleFieldNumber = 1,
    kMessageFieldNumber = 2,
    kMultipleFieldNumber = 3,
  };
  bool has_simple() const;
  private:
  bool _internal_has_simple() const;

  public:
  void clear_simple() ;
  const ::baml_bridge::cffi::v1::BamlValuePromptAstSimple& simple() const;
  [[nodiscard]] ::baml_bridge::cffi::v1::BamlValuePromptAstSimple* PROTOBUF_NULLABLE release_simple();
  ::baml_bridge::cffi::v1::BamlValuePromptAstSimple* PROTOBUF_NONNULL mutable_simple();
  void set_allocated_simple(::baml_bridge::cffi::v1::BamlValuePromptAstSimple* PROTOBUF_NULLABLE value);
  void unsafe_arena_set_allocated_simple(::baml_bridge::cffi::v1::BamlValuePromptAstSimple* PROTOBUF_NULLABLE value);
  ::baml_bridge::cffi::v1::BamlValuePromptAstSimple* PROTOBUF_NULLABLE unsafe_arena_release_simple();

  private:
  const ::baml_bridge::cffi::v1::BamlValuePromptAstSimple& _internal_simple() const;
  ::baml_bridge::cffi::v1::BamlValuePromptAstSimple* PROTOBUF_NONNULL _internal_mutable_simple();

  public:
  bool has_message() const;
  private:
  bool _internal_has_message() const;

  public:
  void clear_message() ;
  const ::baml_bridge::cffi::v1::BamlValuePromptAstMessage& message() const;
  [[nodiscard]] ::baml_bridge::cffi::v1::BamlValuePromptAstMessage* PROTOBUF_NULLABLE release_message();
  ::baml_bridge::cffi::v1::BamlValuePromptAstMessage* PROTOBUF_NONNULL mutable_message();
  void set_allocated_message(::baml_bridge::cffi::v1::BamlValuePromptAstMessage* PROTOBUF_NULLABLE value);
  void unsafe_arena_set_allocated_message(::baml_bridge::cffi::v1::BamlValuePromptAstMessage* PROTOBUF_NULLABLE value);
  ::baml_bridge::cffi::v1::BamlValuePromptAstMessage* PROTOBUF_NULLABLE unsafe_arena_release_message();

  private:
  const ::baml_bridge::cffi::v1::BamlValuePromptAstMessage& _internal_message() const;
  ::baml_bridge::cffi::v1::BamlValuePromptAstMessage* PROTOBUF_NONNULL _internal_mutable_message();

  public:
  bool has_multiple() const;
  private:
  bool _internal_has_multiple() const;

  public:
  void clear_multiple() ;
  const ::baml_bridge::cffi::v1::BamlValuePromptAstMultiple& multiple() const;
  [[nodiscard]] ::baml_bridge::cffi::v1::BamlValuePromptAstMultiple* PROTOBUF_NULLABLE release_multiple();
  ::baml_bridge::cffi::v1::BamlValuePromptAstMultiple* PROTOBUF_NONNULL mutable_multiple();
  void set_allocated_multiple(::baml_bridge::cffi::v1::BamlValuePromptAstMultiple* PROTOBUF_NULLABLE value);
  void unsafe_arena_set_allocated_multiple(::baml_bridge::cffi::v1::BamlValuePromptAstMultiple* PROTOBUF_NULLABLE value);
  ::baml_bridge::cffi::v1::BamlValuePromptAstMultiple* PROTOBUF_NULLABLE unsafe_arena_release_multiple();

  private:
  const ::baml_bridge::cffi::v1::BamlValuePromptAstMultiple& _internal_multiple() const;
  ::baml_bridge::cffi::v1::BamlValuePromptAstMultiple* PROTOBUF_NONNULL _internal_mutable_multiple();

  public:
  void clear_value();
  ValueCase value_case() const;
 private:
  class _Internal;
  void set_has_simple();
  void set_has_message();
  void set_has_multiple();
  inline bool has_value() const;
  inline void clear_has_value();
  friend class ::google::protobuf::internal::TcParser;
  static const ::google::protobuf::internal::TcParseTable<0, 3,
                                   3, 0,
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
        const BamlValuePromptAst& from_msg);
    union ValueUnion {
      constexpr ValueUnion() : _constinit_{} {}
      ::google::protobuf::internal::ConstantInitialized _constinit_;
      ::google::protobuf::MessageLite* PROTOBUF_NULLABLE simple_;
      ::google::protobuf::MessageLite* PROTOBUF_NULLABLE message_;
      ::google::protobuf::MessageLite* PROTOBUF_NULLABLE multiple_;
    } value_;
    ::google::protobuf::internal::CachedSize _cached_size_;
    ::uint32_t _oneof_case_[1];
    PROTOBUF_TSAN_DECLARE_MEMBER
  };
  union { Impl_ _impl_; };
  friend struct ::TableStruct_baml_5fbridge_2fcffi_2fv1_2fbaml_5foutbound_2eproto;
};

extern const ::google::protobuf::internal::ClassDataLite<39> BamlValuePromptAst_class_data_;

class BamlValuePromptAstMultiple final : public ::google::protobuf::MessageLite
 {
 public:
  inline BamlValuePromptAstMultiple() : BamlValuePromptAstMultiple(nullptr) {}
  ~BamlValuePromptAstMultiple() PROTOBUF_FINAL;

#if defined(PROTOBUF_CUSTOM_VTABLE)
  void operator delete(BamlValuePromptAstMultiple* PROTOBUF_NONNULL msg, std::destroying_delete_t) {
    SharedDtor(*msg);
    ::google::protobuf::internal::SizedDelete(msg, sizeof(BamlValuePromptAstMultiple));
  }
#endif

  template <typename = void>
  explicit PROTOBUF_CONSTEXPR BamlValuePromptAstMultiple(::google::protobuf::internal::ConstantInitialized);

  inline BamlValuePromptAstMultiple(const BamlValuePromptAstMultiple& from) : BamlValuePromptAstMultiple(nullptr, from) {}
  inline BamlValuePromptAstMultiple(BamlValuePromptAstMultiple&& from) noexcept
      : BamlValuePromptAstMultiple(nullptr, ::std::move(from)) {}
  inline BamlValuePromptAstMultiple& operator=(const BamlValuePromptAstMultiple& from) {
    CopyFrom(from);
    return *this;
  }
  inline BamlValuePromptAstMultiple& operator=(BamlValuePromptAstMultiple&& from) noexcept {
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

  static const BamlValuePromptAstMultiple& default_instance() {
    return *reinterpret_cast<const BamlValuePromptAstMultiple*>(
        &_BamlValuePromptAstMultiple_default_instance_);
  }
  static constexpr int kIndexInFileMessages = 17;
  friend void swap(BamlValuePromptAstMultiple& a, BamlValuePromptAstMultiple& b) { a.Swap(&b); }
  inline void Swap(BamlValuePromptAstMultiple* PROTOBUF_NONNULL other) {
    if (other == this) return;
    if (::google::protobuf::internal::CanUseInternalSwap(GetArena(), other->GetArena())) {
      InternalSwap(other);
    } else {
      ::google::protobuf::internal::GenericSwap(this, other);
    }
  }
  void UnsafeArenaSwap(BamlValuePromptAstMultiple* PROTOBUF_NONNULL other) {
    if (other == this) return;
    ABSL_DCHECK(GetArena() == other->GetArena());
    InternalSwap(other);
  }

  BamlValuePromptAstMultiple* PROTOBUF_NONNULL New(::google::protobuf::Arena* PROTOBUF_NULLABLE arena = nullptr) const {
    return ::google::protobuf::MessageLite::DefaultConstruct<BamlValuePromptAstMultiple>(arena);
  }
  void CopyFrom(const BamlValuePromptAstMultiple& from);
  void MergeFrom(const BamlValuePromptAstMultiple& from) { BamlValuePromptAstMultiple::MergeImpl(*this, from); }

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
  void InternalSwap(BamlValuePromptAstMultiple* PROTOBUF_NONNULL other);
 private:
  template <typename T>
  friend ::absl::string_view(::google::protobuf::internal::GetAnyMessageName)();
  static ::absl::string_view FullMessageName() { return "baml_bridge.cffi.v1.BamlValuePromptAstMultiple"; }

 protected:
  explicit BamlValuePromptAstMultiple(::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  BamlValuePromptAstMultiple(::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const BamlValuePromptAstMultiple& from);
  BamlValuePromptAstMultiple(
      ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, BamlValuePromptAstMultiple&& from) noexcept
      : BamlValuePromptAstMultiple(arena) {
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
  ::baml_bridge::cffi::v1::BamlValuePromptAst* PROTOBUF_NONNULL mutable_items(int index);
  ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlValuePromptAst>* PROTOBUF_NONNULL mutable_items();

  private:
  const ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlValuePromptAst>& _internal_items() const;
  ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlValuePromptAst>* PROTOBUF_NONNULL _internal_mutable_items();
  public:
  const ::baml_bridge::cffi::v1::BamlValuePromptAst& items(int index) const;
  ::baml_bridge::cffi::v1::BamlValuePromptAst* PROTOBUF_NONNULL add_items();
  const ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlValuePromptAst>& items() const;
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
        const BamlValuePromptAstMultiple& from_msg);
    ::google::protobuf::RepeatedPtrField< ::baml_bridge::cffi::v1::BamlValuePromptAst > items_;
    ::google::protobuf::internal::CachedSize _cached_size_;
    PROTOBUF_TSAN_DECLARE_MEMBER
  };
  union { Impl_ _impl_; };
  friend struct ::TableStruct_baml_5fbridge_2fcffi_2fv1_2fbaml_5foutbound_2eproto;
};

extern const ::google::protobuf::internal::ClassDataLite<47> BamlValuePromptAstMultiple_class_data_;

class BamlOutboundMapEntry final : public ::google::protobuf::MessageLite
 {
 public:
  inline BamlOutboundMapEntry() : BamlOutboundMapEntry(nullptr) {}
  ~BamlOutboundMapEntry() PROTOBUF_FINAL;

#if defined(PROTOBUF_CUSTOM_VTABLE)
  void operator delete(BamlOutboundMapEntry* PROTOBUF_NONNULL msg, std::destroying_delete_t) {
    SharedDtor(*msg);
    ::google::protobuf::internal::SizedDelete(msg, sizeof(BamlOutboundMapEntry));
  }
#endif

  template <typename = void>
  explicit PROTOBUF_CONSTEXPR BamlOutboundMapEntry(::google::protobuf::internal::ConstantInitialized);

  inline BamlOutboundMapEntry(const BamlOutboundMapEntry& from) : BamlOutboundMapEntry(nullptr, from) {}
  inline BamlOutboundMapEntry(BamlOutboundMapEntry&& from) noexcept
      : BamlOutboundMapEntry(nullptr, ::std::move(from)) {}
  inline BamlOutboundMapEntry& operator=(const BamlOutboundMapEntry& from) {
    CopyFrom(from);
    return *this;
  }
  inline BamlOutboundMapEntry& operator=(BamlOutboundMapEntry&& from) noexcept {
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

  static const BamlOutboundMapEntry& default_instance() {
    return *reinterpret_cast<const BamlOutboundMapEntry*>(
        &_BamlOutboundMapEntry_default_instance_);
  }
  static constexpr int kIndexInFileMessages = 8;
  friend void swap(BamlOutboundMapEntry& a, BamlOutboundMapEntry& b) { a.Swap(&b); }
  inline void Swap(BamlOutboundMapEntry* PROTOBUF_NONNULL other) {
    if (other == this) return;
    if (::google::protobuf::internal::CanUseInternalSwap(GetArena(), other->GetArena())) {
      InternalSwap(other);
    } else {
      ::google::protobuf::internal::GenericSwap(this, other);
    }
  }
  void UnsafeArenaSwap(BamlOutboundMapEntry* PROTOBUF_NONNULL other) {
    if (other == this) return;
    ABSL_DCHECK(GetArena() == other->GetArena());
    InternalSwap(other);
  }

  BamlOutboundMapEntry* PROTOBUF_NONNULL New(::google::protobuf::Arena* PROTOBUF_NULLABLE arena = nullptr) const {
    return ::google::protobuf::MessageLite::DefaultConstruct<BamlOutboundMapEntry>(arena);
  }
  void CopyFrom(const BamlOutboundMapEntry& from);
  void MergeFrom(const BamlOutboundMapEntry& from) { BamlOutboundMapEntry::MergeImpl(*this, from); }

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
  void InternalSwap(BamlOutboundMapEntry* PROTOBUF_NONNULL other);
 private:
  template <typename T>
  friend ::absl::string_view(::google::protobuf::internal::GetAnyMessageName)();
  static ::absl::string_view FullMessageName() { return "baml_bridge.cffi.v1.BamlOutboundMapEntry"; }

 protected:
  explicit BamlOutboundMapEntry(::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  BamlOutboundMapEntry(::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const BamlOutboundMapEntry& from);
  BamlOutboundMapEntry(
      ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, BamlOutboundMapEntry&& from) noexcept
      : BamlOutboundMapEntry(arena) {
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
  void clear_key() ;
  const ::std::string& key() const;
  template <typename Arg_ = const ::std::string&, typename... Args_>
  void set_key(Arg_&& arg, Args_... args);
  ::std::string* PROTOBUF_NONNULL mutable_key();
  [[nodiscard]] ::std::string* PROTOBUF_NULLABLE release_key();
  void set_allocated_key(::std::string* PROTOBUF_NULLABLE value);

  private:
  const ::std::string& _internal_key() const;
  PROTOBUF_ALWAYS_INLINE void _internal_set_key(const ::std::string& value);
  ::std::string* PROTOBUF_NONNULL _internal_mutable_key();

  public:
  bool has_value() const;
  void clear_value() ;
  const ::baml_bridge::cffi::v1::BamlOutboundValue& value() const;
  [[nodiscard]] ::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NULLABLE release_value();
  ::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NONNULL mutable_value();
  void set_allocated_value(::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NULLABLE value);
  void unsafe_arena_set_allocated_value(::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NULLABLE value);
  ::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NULLABLE unsafe_arena_release_value();

  private:
  const ::baml_bridge::cffi::v1::BamlOutboundValue& _internal_value() const;
  ::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NONNULL _internal_mutable_value();

  public:
 private:
  class _Internal;
  friend class ::google::protobuf::internal::TcParser;
  static const ::google::protobuf::internal::TcParseTable<1, 2,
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
        const BamlOutboundMapEntry& from_msg);
    ::google::protobuf::internal::HasBits<1> _has_bits_;
    ::google::protobuf::internal::CachedSize _cached_size_;
    ::google::protobuf::internal::ArenaStringPtr key_;
    ::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NULLABLE value_;
    PROTOBUF_TSAN_DECLARE_MEMBER
  };
  union { Impl_ _impl_; };
  friend struct ::TableStruct_baml_5fbridge_2fcffi_2fv1_2fbaml_5foutbound_2eproto;
};

extern const ::google::protobuf::internal::ClassDataLite<41> BamlOutboundMapEntry_class_data_;

class BamlOutboundValue final : public ::google::protobuf::MessageLite
 {
 public:
  inline BamlOutboundValue() : BamlOutboundValue(nullptr) {}
  ~BamlOutboundValue() PROTOBUF_FINAL;

#if defined(PROTOBUF_CUSTOM_VTABLE)
  void operator delete(BamlOutboundValue* PROTOBUF_NONNULL msg, std::destroying_delete_t) {
    SharedDtor(*msg);
    ::google::protobuf::internal::SizedDelete(msg, sizeof(BamlOutboundValue));
  }
#endif

  template <typename = void>
  explicit PROTOBUF_CONSTEXPR BamlOutboundValue(::google::protobuf::internal::ConstantInitialized);

  inline BamlOutboundValue(const BamlOutboundValue& from) : BamlOutboundValue(nullptr, from) {}
  inline BamlOutboundValue(BamlOutboundValue&& from) noexcept
      : BamlOutboundValue(nullptr, ::std::move(from)) {}
  inline BamlOutboundValue& operator=(const BamlOutboundValue& from) {
    CopyFrom(from);
    return *this;
  }
  inline BamlOutboundValue& operator=(BamlOutboundValue&& from) noexcept {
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

  static const BamlOutboundValue& default_instance() {
    return *reinterpret_cast<const BamlOutboundValue*>(
        &_BamlOutboundValue_default_instance_);
  }
  enum ValueCase {
    kNullValue = 2,
    kStringValue = 3,
    kIntValue = 4,
    kFloatValue = 5,
    kBoolValue = 6,
    kClassValue = 7,
    kEnumValue = 8,
    kLiteralValue = 9,
    kListValue = 11,
    kMapValue = 12,
    kUnionVariantValue = 13,
    kHandleValue = 16,
    kMediaValue = 17,
    kPromptAstValue = 18,
    kUint8ArrayValue = 19,
    kBigintValue = 20,
    kTyValue = 21,
    kTupleValue = 23,
    VALUE_NOT_SET = 0,
  };
  static constexpr int kIndexInFileMessages = 3;
  friend void swap(BamlOutboundValue& a, BamlOutboundValue& b) { a.Swap(&b); }
  inline void Swap(BamlOutboundValue* PROTOBUF_NONNULL other) {
    if (other == this) return;
    if (::google::protobuf::internal::CanUseInternalSwap(GetArena(), other->GetArena())) {
      InternalSwap(other);
    } else {
      ::google::protobuf::internal::GenericSwap(this, other);
    }
  }
  void UnsafeArenaSwap(BamlOutboundValue* PROTOBUF_NONNULL other) {
    if (other == this) return;
    ABSL_DCHECK(GetArena() == other->GetArena());
    InternalSwap(other);
  }

  BamlOutboundValue* PROTOBUF_NONNULL New(::google::protobuf::Arena* PROTOBUF_NULLABLE arena = nullptr) const {
    return ::google::protobuf::MessageLite::DefaultConstruct<BamlOutboundValue>(arena);
  }
  void CopyFrom(const BamlOutboundValue& from);
  void MergeFrom(const BamlOutboundValue& from) { BamlOutboundValue::MergeImpl(*this, from); }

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
  void InternalSwap(BamlOutboundValue* PROTOBUF_NONNULL other);
 private:
  template <typename T>
  friend ::absl::string_view(::google::protobuf::internal::GetAnyMessageName)();
  static ::absl::string_view FullMessageName() { return "baml_bridge.cffi.v1.BamlOutboundValue"; }

 protected:
  explicit BamlOutboundValue(::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  BamlOutboundValue(::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const BamlOutboundValue& from);
  BamlOutboundValue(
      ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, BamlOutboundValue&& from) noexcept
      : BamlOutboundValue(arena) {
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
    kNullValueFieldNumber = 2,
    kStringValueFieldNumber = 3,
    kIntValueFieldNumber = 4,
    kFloatValueFieldNumber = 5,
    kBoolValueFieldNumber = 6,
    kClassValueFieldNumber = 7,
    kEnumValueFieldNumber = 8,
    kLiteralValueFieldNumber = 9,
    kListValueFieldNumber = 11,
    kMapValueFieldNumber = 12,
    kUnionVariantValueFieldNumber = 13,
    kHandleValueFieldNumber = 16,
    kMediaValueFieldNumber = 17,
    kPromptAstValueFieldNumber = 18,
    kUint8ArrayValueFieldNumber = 19,
    kBigintValueFieldNumber = 20,
    kTyValueFieldNumber = 21,
    kTupleValueFieldNumber = 23,
  };
  bool has_null_value() const;
  private:
  bool _internal_has_null_value() const;

  public:
  void clear_null_value() ;
  const ::baml_bridge::cffi::v1::BamlValueNull& null_value() const;
  [[nodiscard]] ::baml_bridge::cffi::v1::BamlValueNull* PROTOBUF_NULLABLE release_null_value();
  ::baml_bridge::cffi::v1::BamlValueNull* PROTOBUF_NONNULL mutable_null_value();
  void set_allocated_null_value(::baml_bridge::cffi::v1::BamlValueNull* PROTOBUF_NULLABLE value);
  void unsafe_arena_set_allocated_null_value(::baml_bridge::cffi::v1::BamlValueNull* PROTOBUF_NULLABLE value);
  ::baml_bridge::cffi::v1::BamlValueNull* PROTOBUF_NULLABLE unsafe_arena_release_null_value();

  private:
  const ::baml_bridge::cffi::v1::BamlValueNull& _internal_null_value() const;
  ::baml_bridge::cffi::v1::BamlValueNull* PROTOBUF_NONNULL _internal_mutable_null_value();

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
  bool has_class_value() const;
  private:
  bool _internal_has_class_value() const;

  public:
  void clear_class_value() ;
  const ::baml_bridge::cffi::v1::BamlValueClass& class_value() const;
  [[nodiscard]] ::baml_bridge::cffi::v1::BamlValueClass* PROTOBUF_NULLABLE release_class_value();
  ::baml_bridge::cffi::v1::BamlValueClass* PROTOBUF_NONNULL mutable_class_value();
  void set_allocated_class_value(::baml_bridge::cffi::v1::BamlValueClass* PROTOBUF_NULLABLE value);
  void unsafe_arena_set_allocated_class_value(::baml_bridge::cffi::v1::BamlValueClass* PROTOBUF_NULLABLE value);
  ::baml_bridge::cffi::v1::BamlValueClass* PROTOBUF_NULLABLE unsafe_arena_release_class_value();

  private:
  const ::baml_bridge::cffi::v1::BamlValueClass& _internal_class_value() const;
  ::baml_bridge::cffi::v1::BamlValueClass* PROTOBUF_NONNULL _internal_mutable_class_value();

  public:
  bool has_enum_value() const;
  private:
  bool _internal_has_enum_value() const;

  public:
  void clear_enum_value() ;
  const ::baml_bridge::cffi::v1::BamlValueEnum& enum_value() const;
  [[nodiscard]] ::baml_bridge::cffi::v1::BamlValueEnum* PROTOBUF_NULLABLE release_enum_value();
  ::baml_bridge::cffi::v1::BamlValueEnum* PROTOBUF_NONNULL mutable_enum_value();
  void set_allocated_enum_value(::baml_bridge::cffi::v1::BamlValueEnum* PROTOBUF_NULLABLE value);
  void unsafe_arena_set_allocated_enum_value(::baml_bridge::cffi::v1::BamlValueEnum* PROTOBUF_NULLABLE value);
  ::baml_bridge::cffi::v1::BamlValueEnum* PROTOBUF_NULLABLE unsafe_arena_release_enum_value();

  private:
  const ::baml_bridge::cffi::v1::BamlValueEnum& _internal_enum_value() const;
  ::baml_bridge::cffi::v1::BamlValueEnum* PROTOBUF_NONNULL _internal_mutable_enum_value();

  public:
  bool has_literal_value() const;
  private:
  bool _internal_has_literal_value() const;

  public:
  void clear_literal_value() ;
  const ::baml_bridge::cffi::v1::BamlLiteralValue& literal_value() const;
  [[nodiscard]] ::baml_bridge::cffi::v1::BamlLiteralValue* PROTOBUF_NULLABLE release_literal_value();
  ::baml_bridge::cffi::v1::BamlLiteralValue* PROTOBUF_NONNULL mutable_literal_value();
  void set_allocated_literal_value(::baml_bridge::cffi::v1::BamlLiteralValue* PROTOBUF_NULLABLE value);
  void unsafe_arena_set_allocated_literal_value(::baml_bridge::cffi::v1::BamlLiteralValue* PROTOBUF_NULLABLE value);
  ::baml_bridge::cffi::v1::BamlLiteralValue* PROTOBUF_NULLABLE unsafe_arena_release_literal_value();

  private:
  const ::baml_bridge::cffi::v1::BamlLiteralValue& _internal_literal_value() const;
  ::baml_bridge::cffi::v1::BamlLiteralValue* PROTOBUF_NONNULL _internal_mutable_literal_value();

  public:
  bool has_list_value() const;
  private:
  bool _internal_has_list_value() const;

  public:
  void clear_list_value() ;
  const ::baml_bridge::cffi::v1::BamlValueList& list_value() const;
  [[nodiscard]] ::baml_bridge::cffi::v1::BamlValueList* PROTOBUF_NULLABLE release_list_value();
  ::baml_bridge::cffi::v1::BamlValueList* PROTOBUF_NONNULL mutable_list_value();
  void set_allocated_list_value(::baml_bridge::cffi::v1::BamlValueList* PROTOBUF_NULLABLE value);
  void unsafe_arena_set_allocated_list_value(::baml_bridge::cffi::v1::BamlValueList* PROTOBUF_NULLABLE value);
  ::baml_bridge::cffi::v1::BamlValueList* PROTOBUF_NULLABLE unsafe_arena_release_list_value();

  private:
  const ::baml_bridge::cffi::v1::BamlValueList& _internal_list_value() const;
  ::baml_bridge::cffi::v1::BamlValueList* PROTOBUF_NONNULL _internal_mutable_list_value();

  public:
  bool has_map_value() const;
  private:
  bool _internal_has_map_value() const;

  public:
  void clear_map_value() ;
  const ::baml_bridge::cffi::v1::BamlValueMap& map_value() const;
  [[nodiscard]] ::baml_bridge::cffi::v1::BamlValueMap* PROTOBUF_NULLABLE release_map_value();
  ::baml_bridge::cffi::v1::BamlValueMap* PROTOBUF_NONNULL mutable_map_value();
  void set_allocated_map_value(::baml_bridge::cffi::v1::BamlValueMap* PROTOBUF_NULLABLE value);
  void unsafe_arena_set_allocated_map_value(::baml_bridge::cffi::v1::BamlValueMap* PROTOBUF_NULLABLE value);
  ::baml_bridge::cffi::v1::BamlValueMap* PROTOBUF_NULLABLE unsafe_arena_release_map_value();

  private:
  const ::baml_bridge::cffi::v1::BamlValueMap& _internal_map_value() const;
  ::baml_bridge::cffi::v1::BamlValueMap* PROTOBUF_NONNULL _internal_mutable_map_value();

  public:
  bool has_union_variant_value() const;
  private:
  bool _internal_has_union_variant_value() const;

  public:
  void clear_union_variant_value() ;
  const ::baml_bridge::cffi::v1::BamlValueUnionVariant& union_variant_value() const;
  [[nodiscard]] ::baml_bridge::cffi::v1::BamlValueUnionVariant* PROTOBUF_NULLABLE release_union_variant_value();
  ::baml_bridge::cffi::v1::BamlValueUnionVariant* PROTOBUF_NONNULL mutable_union_variant_value();
  void set_allocated_union_variant_value(::baml_bridge::cffi::v1::BamlValueUnionVariant* PROTOBUF_NULLABLE value);
  void unsafe_arena_set_allocated_union_variant_value(::baml_bridge::cffi::v1::BamlValueUnionVariant* PROTOBUF_NULLABLE value);
  ::baml_bridge::cffi::v1::BamlValueUnionVariant* PROTOBUF_NULLABLE unsafe_arena_release_union_variant_value();

  private:
  const ::baml_bridge::cffi::v1::BamlValueUnionVariant& _internal_union_variant_value() const;
  ::baml_bridge::cffi::v1::BamlValueUnionVariant* PROTOBUF_NONNULL _internal_mutable_union_variant_value();

  public:
  bool has_handle_value() const;
  private:
  bool _internal_has_handle_value() const;

  public:
  void clear_handle_value() ;
  const ::baml_bridge::cffi::v1::BamlOutboundHandle& handle_value() const;
  [[nodiscard]] ::baml_bridge::cffi::v1::BamlOutboundHandle* PROTOBUF_NULLABLE release_handle_value();
  ::baml_bridge::cffi::v1::BamlOutboundHandle* PROTOBUF_NONNULL mutable_handle_value();
  void set_allocated_handle_value(::baml_bridge::cffi::v1::BamlOutboundHandle* PROTOBUF_NULLABLE value);
  void unsafe_arena_set_allocated_handle_value(::baml_bridge::cffi::v1::BamlOutboundHandle* PROTOBUF_NULLABLE value);
  ::baml_bridge::cffi::v1::BamlOutboundHandle* PROTOBUF_NULLABLE unsafe_arena_release_handle_value();

  private:
  const ::baml_bridge::cffi::v1::BamlOutboundHandle& _internal_handle_value() const;
  ::baml_bridge::cffi::v1::BamlOutboundHandle* PROTOBUF_NONNULL _internal_mutable_handle_value();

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
  bool has_tuple_value() const;
  private:
  bool _internal_has_tuple_value() const;

  public:
  void clear_tuple_value() ;
  const ::baml_bridge::cffi::v1::BamlValueTuple& tuple_value() const;
  [[nodiscard]] ::baml_bridge::cffi::v1::BamlValueTuple* PROTOBUF_NULLABLE release_tuple_value();
  ::baml_bridge::cffi::v1::BamlValueTuple* PROTOBUF_NONNULL mutable_tuple_value();
  void set_allocated_tuple_value(::baml_bridge::cffi::v1::BamlValueTuple* PROTOBUF_NULLABLE value);
  void unsafe_arena_set_allocated_tuple_value(::baml_bridge::cffi::v1::BamlValueTuple* PROTOBUF_NULLABLE value);
  ::baml_bridge::cffi::v1::BamlValueTuple* PROTOBUF_NULLABLE unsafe_arena_release_tuple_value();

  private:
  const ::baml_bridge::cffi::v1::BamlValueTuple& _internal_tuple_value() const;
  ::baml_bridge::cffi::v1::BamlValueTuple* PROTOBUF_NONNULL _internal_mutable_tuple_value();

  public:
  void clear_value();
  ValueCase value_case() const;
 private:
  class _Internal;
  void set_has_null_value();
  void set_has_string_value();
  void set_has_int_value();
  void set_has_float_value();
  void set_has_bool_value();
  void set_has_class_value();
  void set_has_enum_value();
  void set_has_literal_value();
  void set_has_list_value();
  void set_has_map_value();
  void set_has_union_variant_value();
  void set_has_handle_value();
  void set_has_media_value();
  void set_has_prompt_ast_value();
  void set_has_uint8array_value();
  void set_has_bigint_value();
  void set_has_ty_value();
  void set_has_tuple_value();
  inline bool has_value() const;
  inline void clear_has_value();
  friend class ::google::protobuf::internal::TcParser;
  static const ::google::protobuf::internal::TcParseTable<0, 18,
                                   12, 86,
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
        const BamlOutboundValue& from_msg);
    union ValueUnion {
      constexpr ValueUnion() : _constinit_{} {}
      ::google::protobuf::internal::ConstantInitialized _constinit_;
      ::google::protobuf::MessageLite* PROTOBUF_NULLABLE null_value_;
      ::google::protobuf::internal::ArenaStringPtr string_value_;
      ::int64_t int_value_;
      double float_value_;
      bool bool_value_;
      ::google::protobuf::MessageLite* PROTOBUF_NULLABLE class_value_;
      ::google::protobuf::MessageLite* PROTOBUF_NULLABLE enum_value_;
      ::google::protobuf::MessageLite* PROTOBUF_NULLABLE literal_value_;
      ::google::protobuf::MessageLite* PROTOBUF_NULLABLE list_value_;
      ::google::protobuf::MessageLite* PROTOBUF_NULLABLE map_value_;
      ::google::protobuf::MessageLite* PROTOBUF_NULLABLE union_variant_value_;
      ::google::protobuf::MessageLite* PROTOBUF_NULLABLE handle_value_;
      ::google::protobuf::MessageLite* PROTOBUF_NULLABLE media_value_;
      ::google::protobuf::MessageLite* PROTOBUF_NULLABLE prompt_ast_value_;
      ::google::protobuf::internal::ArenaStringPtr uint8array_value_;
      ::google::protobuf::internal::ArenaStringPtr bigint_value_;
      ::google::protobuf::MessageLite* PROTOBUF_NULLABLE ty_value_;
      ::google::protobuf::MessageLite* PROTOBUF_NULLABLE tuple_value_;
    } value_;
    ::google::protobuf::internal::CachedSize _cached_size_;
    ::uint32_t _oneof_case_[1];
    PROTOBUF_TSAN_DECLARE_MEMBER
  };
  union { Impl_ _impl_; };
  friend struct ::TableStruct_baml_5fbridge_2fcffi_2fv1_2fbaml_5foutbound_2eproto;
};

extern const ::google::protobuf::internal::ClassDataLite<38> BamlOutboundValue_class_data_;

class BamlValueClass final : public ::google::protobuf::MessageLite
 {
 public:
  inline BamlValueClass() : BamlValueClass(nullptr) {}
  ~BamlValueClass() PROTOBUF_FINAL;

#if defined(PROTOBUF_CUSTOM_VTABLE)
  void operator delete(BamlValueClass* PROTOBUF_NONNULL msg, std::destroying_delete_t) {
    SharedDtor(*msg);
    ::google::protobuf::internal::SizedDelete(msg, sizeof(BamlValueClass));
  }
#endif

  template <typename = void>
  explicit PROTOBUF_CONSTEXPR BamlValueClass(::google::protobuf::internal::ConstantInitialized);

  inline BamlValueClass(const BamlValueClass& from) : BamlValueClass(nullptr, from) {}
  inline BamlValueClass(BamlValueClass&& from) noexcept
      : BamlValueClass(nullptr, ::std::move(from)) {}
  inline BamlValueClass& operator=(const BamlValueClass& from) {
    CopyFrom(from);
    return *this;
  }
  inline BamlValueClass& operator=(BamlValueClass&& from) noexcept {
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

  static const BamlValueClass& default_instance() {
    return *reinterpret_cast<const BamlValueClass*>(
        &_BamlValueClass_default_instance_);
  }
  static constexpr int kIndexInFileMessages = 10;
  friend void swap(BamlValueClass& a, BamlValueClass& b) { a.Swap(&b); }
  inline void Swap(BamlValueClass* PROTOBUF_NONNULL other) {
    if (other == this) return;
    if (::google::protobuf::internal::CanUseInternalSwap(GetArena(), other->GetArena())) {
      InternalSwap(other);
    } else {
      ::google::protobuf::internal::GenericSwap(this, other);
    }
  }
  void UnsafeArenaSwap(BamlValueClass* PROTOBUF_NONNULL other) {
    if (other == this) return;
    ABSL_DCHECK(GetArena() == other->GetArena());
    InternalSwap(other);
  }

  BamlValueClass* PROTOBUF_NONNULL New(::google::protobuf::Arena* PROTOBUF_NULLABLE arena = nullptr) const {
    return ::google::protobuf::MessageLite::DefaultConstruct<BamlValueClass>(arena);
  }
  void CopyFrom(const BamlValueClass& from);
  void MergeFrom(const BamlValueClass& from) { BamlValueClass::MergeImpl(*this, from); }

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
  void InternalSwap(BamlValueClass* PROTOBUF_NONNULL other);
 private:
  template <typename T>
  friend ::absl::string_view(::google::protobuf::internal::GetAnyMessageName)();
  static ::absl::string_view FullMessageName() { return "baml_bridge.cffi.v1.BamlValueClass"; }

 protected:
  explicit BamlValueClass(::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  BamlValueClass(::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const BamlValueClass& from);
  BamlValueClass(
      ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, BamlValueClass&& from) noexcept
      : BamlValueClass(arena) {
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
    kTypeArgsFieldNumber = 3,
    kNameFieldNumber = 1,
  };
  int fields_size() const;
  private:
  int _internal_fields_size() const;

  public:
  void clear_fields() ;
  ::baml_bridge::cffi::v1::BamlOutboundMapEntry* PROTOBUF_NONNULL mutable_fields(int index);
  ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlOutboundMapEntry>* PROTOBUF_NONNULL mutable_fields();

  private:
  const ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlOutboundMapEntry>& _internal_fields() const;
  ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlOutboundMapEntry>* PROTOBUF_NONNULL _internal_mutable_fields();
  public:
  const ::baml_bridge::cffi::v1::BamlOutboundMapEntry& fields(int index) const;
  ::baml_bridge::cffi::v1::BamlOutboundMapEntry* PROTOBUF_NONNULL add_fields();
  const ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlOutboundMapEntry>& fields() const;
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
 private:
  class _Internal;
  friend class ::google::protobuf::internal::TcParser;
  static const ::google::protobuf::internal::TcParseTable<2, 3,
                                   2, 47,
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
        const BamlValueClass& from_msg);
    ::google::protobuf::internal::HasBits<1> _has_bits_;
    ::google::protobuf::internal::CachedSize _cached_size_;
    ::google::protobuf::RepeatedPtrField< ::baml_bridge::cffi::v1::BamlOutboundMapEntry > fields_;
    ::google::protobuf::RepeatedPtrField< ::baml_bridge::cffi::v1::BamlTy > type_args_;
    ::google::protobuf::internal::ArenaStringPtr name_;
    PROTOBUF_TSAN_DECLARE_MEMBER
  };
  union { Impl_ _impl_; };
  friend struct ::TableStruct_baml_5fbridge_2fcffi_2fv1_2fbaml_5foutbound_2eproto;
};

extern const ::google::protobuf::internal::ClassDataLite<35> BamlValueClass_class_data_;

class BamlValueList final : public ::google::protobuf::MessageLite
 {
 public:
  inline BamlValueList() : BamlValueList(nullptr) {}
  ~BamlValueList() PROTOBUF_FINAL;

#if defined(PROTOBUF_CUSTOM_VTABLE)
  void operator delete(BamlValueList* PROTOBUF_NONNULL msg, std::destroying_delete_t) {
    SharedDtor(*msg);
    ::google::protobuf::internal::SizedDelete(msg, sizeof(BamlValueList));
  }
#endif

  template <typename = void>
  explicit PROTOBUF_CONSTEXPR BamlValueList(::google::protobuf::internal::ConstantInitialized);

  inline BamlValueList(const BamlValueList& from) : BamlValueList(nullptr, from) {}
  inline BamlValueList(BamlValueList&& from) noexcept
      : BamlValueList(nullptr, ::std::move(from)) {}
  inline BamlValueList& operator=(const BamlValueList& from) {
    CopyFrom(from);
    return *this;
  }
  inline BamlValueList& operator=(BamlValueList&& from) noexcept {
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

  static const BamlValueList& default_instance() {
    return *reinterpret_cast<const BamlValueList*>(
        &_BamlValueList_default_instance_);
  }
  static constexpr int kIndexInFileMessages = 6;
  friend void swap(BamlValueList& a, BamlValueList& b) { a.Swap(&b); }
  inline void Swap(BamlValueList* PROTOBUF_NONNULL other) {
    if (other == this) return;
    if (::google::protobuf::internal::CanUseInternalSwap(GetArena(), other->GetArena())) {
      InternalSwap(other);
    } else {
      ::google::protobuf::internal::GenericSwap(this, other);
    }
  }
  void UnsafeArenaSwap(BamlValueList* PROTOBUF_NONNULL other) {
    if (other == this) return;
    ABSL_DCHECK(GetArena() == other->GetArena());
    InternalSwap(other);
  }

  BamlValueList* PROTOBUF_NONNULL New(::google::protobuf::Arena* PROTOBUF_NULLABLE arena = nullptr) const {
    return ::google::protobuf::MessageLite::DefaultConstruct<BamlValueList>(arena);
  }
  void CopyFrom(const BamlValueList& from);
  void MergeFrom(const BamlValueList& from) { BamlValueList::MergeImpl(*this, from); }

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
  void InternalSwap(BamlValueList* PROTOBUF_NONNULL other);
 private:
  template <typename T>
  friend ::absl::string_view(::google::protobuf::internal::GetAnyMessageName)();
  static ::absl::string_view FullMessageName() { return "baml_bridge.cffi.v1.BamlValueList"; }

 protected:
  explicit BamlValueList(::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  BamlValueList(::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const BamlValueList& from);
  BamlValueList(
      ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, BamlValueList&& from) noexcept
      : BamlValueList(arena) {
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
    kItemsFieldNumber = 2,
    kItemTypeFieldNumber = 1,
  };
  int items_size() const;
  private:
  int _internal_items_size() const;

  public:
  void clear_items() ;
  ::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NONNULL mutable_items(int index);
  ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlOutboundValue>* PROTOBUF_NONNULL mutable_items();

  private:
  const ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlOutboundValue>& _internal_items() const;
  ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlOutboundValue>* PROTOBUF_NONNULL _internal_mutable_items();
  public:
  const ::baml_bridge::cffi::v1::BamlOutboundValue& items(int index) const;
  ::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NONNULL add_items();
  const ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlOutboundValue>& items() const;
  bool has_item_type() const;
  void clear_item_type() ;
  const ::baml_bridge::cffi::v1::BamlTy& item_type() const;
  [[nodiscard]] ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE release_item_type();
  ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL mutable_item_type();
  void set_allocated_item_type(::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE value);
  void unsafe_arena_set_allocated_item_type(::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE value);
  ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE unsafe_arena_release_item_type();

  private:
  const ::baml_bridge::cffi::v1::BamlTy& _internal_item_type() const;
  ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL _internal_mutable_item_type();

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
        const BamlValueList& from_msg);
    ::google::protobuf::internal::HasBits<1> _has_bits_;
    ::google::protobuf::internal::CachedSize _cached_size_;
    ::google::protobuf::RepeatedPtrField< ::baml_bridge::cffi::v1::BamlOutboundValue > items_;
    ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE item_type_;
    PROTOBUF_TSAN_DECLARE_MEMBER
  };
  union { Impl_ _impl_; };
  friend struct ::TableStruct_baml_5fbridge_2fcffi_2fv1_2fbaml_5foutbound_2eproto;
};

extern const ::google::protobuf::internal::ClassDataLite<34> BamlValueList_class_data_;

class BamlValueMap final : public ::google::protobuf::MessageLite
 {
 public:
  inline BamlValueMap() : BamlValueMap(nullptr) {}
  ~BamlValueMap() PROTOBUF_FINAL;

#if defined(PROTOBUF_CUSTOM_VTABLE)
  void operator delete(BamlValueMap* PROTOBUF_NONNULL msg, std::destroying_delete_t) {
    SharedDtor(*msg);
    ::google::protobuf::internal::SizedDelete(msg, sizeof(BamlValueMap));
  }
#endif

  template <typename = void>
  explicit PROTOBUF_CONSTEXPR BamlValueMap(::google::protobuf::internal::ConstantInitialized);

  inline BamlValueMap(const BamlValueMap& from) : BamlValueMap(nullptr, from) {}
  inline BamlValueMap(BamlValueMap&& from) noexcept
      : BamlValueMap(nullptr, ::std::move(from)) {}
  inline BamlValueMap& operator=(const BamlValueMap& from) {
    CopyFrom(from);
    return *this;
  }
  inline BamlValueMap& operator=(BamlValueMap&& from) noexcept {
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

  static const BamlValueMap& default_instance() {
    return *reinterpret_cast<const BamlValueMap*>(
        &_BamlValueMap_default_instance_);
  }
  static constexpr int kIndexInFileMessages = 9;
  friend void swap(BamlValueMap& a, BamlValueMap& b) { a.Swap(&b); }
  inline void Swap(BamlValueMap* PROTOBUF_NONNULL other) {
    if (other == this) return;
    if (::google::protobuf::internal::CanUseInternalSwap(GetArena(), other->GetArena())) {
      InternalSwap(other);
    } else {
      ::google::protobuf::internal::GenericSwap(this, other);
    }
  }
  void UnsafeArenaSwap(BamlValueMap* PROTOBUF_NONNULL other) {
    if (other == this) return;
    ABSL_DCHECK(GetArena() == other->GetArena());
    InternalSwap(other);
  }

  BamlValueMap* PROTOBUF_NONNULL New(::google::protobuf::Arena* PROTOBUF_NULLABLE arena = nullptr) const {
    return ::google::protobuf::MessageLite::DefaultConstruct<BamlValueMap>(arena);
  }
  void CopyFrom(const BamlValueMap& from);
  void MergeFrom(const BamlValueMap& from) { BamlValueMap::MergeImpl(*this, from); }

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
  void InternalSwap(BamlValueMap* PROTOBUF_NONNULL other);
 private:
  template <typename T>
  friend ::absl::string_view(::google::protobuf::internal::GetAnyMessageName)();
  static ::absl::string_view FullMessageName() { return "baml_bridge.cffi.v1.BamlValueMap"; }

 protected:
  explicit BamlValueMap(::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  BamlValueMap(::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const BamlValueMap& from);
  BamlValueMap(
      ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, BamlValueMap&& from) noexcept
      : BamlValueMap(arena) {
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
    kEntriesFieldNumber = 3,
    kKeyTypeFieldNumber = 1,
    kValueTypeFieldNumber = 2,
  };
  int entries_size() const;
  private:
  int _internal_entries_size() const;

  public:
  void clear_entries() ;
  ::baml_bridge::cffi::v1::BamlOutboundMapEntry* PROTOBUF_NONNULL mutable_entries(int index);
  ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlOutboundMapEntry>* PROTOBUF_NONNULL mutable_entries();

  private:
  const ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlOutboundMapEntry>& _internal_entries() const;
  ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlOutboundMapEntry>* PROTOBUF_NONNULL _internal_mutable_entries();
  public:
  const ::baml_bridge::cffi::v1::BamlOutboundMapEntry& entries(int index) const;
  ::baml_bridge::cffi::v1::BamlOutboundMapEntry* PROTOBUF_NONNULL add_entries();
  const ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlOutboundMapEntry>& entries() const;
  bool has_key_type() const;
  void clear_key_type() ;
  const ::baml_bridge::cffi::v1::BamlTy& key_type() const;
  [[nodiscard]] ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE release_key_type();
  ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL mutable_key_type();
  void set_allocated_key_type(::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE value);
  void unsafe_arena_set_allocated_key_type(::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE value);
  ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE unsafe_arena_release_key_type();

  private:
  const ::baml_bridge::cffi::v1::BamlTy& _internal_key_type() const;
  ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL _internal_mutable_key_type();

  public:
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
 private:
  class _Internal;
  friend class ::google::protobuf::internal::TcParser;
  static const ::google::protobuf::internal::TcParseTable<2, 3,
                                   3, 0,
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
        const BamlValueMap& from_msg);
    ::google::protobuf::internal::HasBits<1> _has_bits_;
    ::google::protobuf::internal::CachedSize _cached_size_;
    ::google::protobuf::RepeatedPtrField< ::baml_bridge::cffi::v1::BamlOutboundMapEntry > entries_;
    ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE key_type_;
    ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE value_type_;
    PROTOBUF_TSAN_DECLARE_MEMBER
  };
  union { Impl_ _impl_; };
  friend struct ::TableStruct_baml_5fbridge_2fcffi_2fv1_2fbaml_5foutbound_2eproto;
};

extern const ::google::protobuf::internal::ClassDataLite<33> BamlValueMap_class_data_;

class BamlValueTuple final : public ::google::protobuf::MessageLite
 {
 public:
  inline BamlValueTuple() : BamlValueTuple(nullptr) {}
  ~BamlValueTuple() PROTOBUF_FINAL;

#if defined(PROTOBUF_CUSTOM_VTABLE)
  void operator delete(BamlValueTuple* PROTOBUF_NONNULL msg, std::destroying_delete_t) {
    SharedDtor(*msg);
    ::google::protobuf::internal::SizedDelete(msg, sizeof(BamlValueTuple));
  }
#endif

  template <typename = void>
  explicit PROTOBUF_CONSTEXPR BamlValueTuple(::google::protobuf::internal::ConstantInitialized);

  inline BamlValueTuple(const BamlValueTuple& from) : BamlValueTuple(nullptr, from) {}
  inline BamlValueTuple(BamlValueTuple&& from) noexcept
      : BamlValueTuple(nullptr, ::std::move(from)) {}
  inline BamlValueTuple& operator=(const BamlValueTuple& from) {
    CopyFrom(from);
    return *this;
  }
  inline BamlValueTuple& operator=(BamlValueTuple&& from) noexcept {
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

  static const BamlValueTuple& default_instance() {
    return *reinterpret_cast<const BamlValueTuple*>(
        &_BamlValueTuple_default_instance_);
  }
  static constexpr int kIndexInFileMessages = 7;
  friend void swap(BamlValueTuple& a, BamlValueTuple& b) { a.Swap(&b); }
  inline void Swap(BamlValueTuple* PROTOBUF_NONNULL other) {
    if (other == this) return;
    if (::google::protobuf::internal::CanUseInternalSwap(GetArena(), other->GetArena())) {
      InternalSwap(other);
    } else {
      ::google::protobuf::internal::GenericSwap(this, other);
    }
  }
  void UnsafeArenaSwap(BamlValueTuple* PROTOBUF_NONNULL other) {
    if (other == this) return;
    ABSL_DCHECK(GetArena() == other->GetArena());
    InternalSwap(other);
  }

  BamlValueTuple* PROTOBUF_NONNULL New(::google::protobuf::Arena* PROTOBUF_NULLABLE arena = nullptr) const {
    return ::google::protobuf::MessageLite::DefaultConstruct<BamlValueTuple>(arena);
  }
  void CopyFrom(const BamlValueTuple& from);
  void MergeFrom(const BamlValueTuple& from) { BamlValueTuple::MergeImpl(*this, from); }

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
  void InternalSwap(BamlValueTuple* PROTOBUF_NONNULL other);
 private:
  template <typename T>
  friend ::absl::string_view(::google::protobuf::internal::GetAnyMessageName)();
  static ::absl::string_view FullMessageName() { return "baml_bridge.cffi.v1.BamlValueTuple"; }

 protected:
  explicit BamlValueTuple(::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  BamlValueTuple(::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const BamlValueTuple& from);
  BamlValueTuple(
      ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, BamlValueTuple&& from) noexcept
      : BamlValueTuple(arena) {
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
    kTupleTypeFieldNumber = 2,
  };
  int items_size() const;
  private:
  int _internal_items_size() const;

  public:
  void clear_items() ;
  ::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NONNULL mutable_items(int index);
  ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlOutboundValue>* PROTOBUF_NONNULL mutable_items();

  private:
  const ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlOutboundValue>& _internal_items() const;
  ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlOutboundValue>* PROTOBUF_NONNULL _internal_mutable_items();
  public:
  const ::baml_bridge::cffi::v1::BamlOutboundValue& items(int index) const;
  ::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NONNULL add_items();
  const ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlOutboundValue>& items() const;
  bool has_tuple_type() const;
  void clear_tuple_type() ;
  const ::baml_bridge::cffi::v1::BamlTy& tuple_type() const;
  [[nodiscard]] ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE release_tuple_type();
  ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL mutable_tuple_type();
  void set_allocated_tuple_type(::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE value);
  void unsafe_arena_set_allocated_tuple_type(::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE value);
  ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE unsafe_arena_release_tuple_type();

  private:
  const ::baml_bridge::cffi::v1::BamlTy& _internal_tuple_type() const;
  ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL _internal_mutable_tuple_type();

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
        const BamlValueTuple& from_msg);
    ::google::protobuf::internal::HasBits<1> _has_bits_;
    ::google::protobuf::internal::CachedSize _cached_size_;
    ::google::protobuf::RepeatedPtrField< ::baml_bridge::cffi::v1::BamlOutboundValue > items_;
    ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE tuple_type_;
    PROTOBUF_TSAN_DECLARE_MEMBER
  };
  union { Impl_ _impl_; };
  friend struct ::TableStruct_baml_5fbridge_2fcffi_2fv1_2fbaml_5foutbound_2eproto;
};

extern const ::google::protobuf::internal::ClassDataLite<35> BamlValueTuple_class_data_;

class BamlValueUnionVariant final : public ::google::protobuf::MessageLite
 {
 public:
  inline BamlValueUnionVariant() : BamlValueUnionVariant(nullptr) {}
  ~BamlValueUnionVariant() PROTOBUF_FINAL;

#if defined(PROTOBUF_CUSTOM_VTABLE)
  void operator delete(BamlValueUnionVariant* PROTOBUF_NONNULL msg, std::destroying_delete_t) {
    SharedDtor(*msg);
    ::google::protobuf::internal::SizedDelete(msg, sizeof(BamlValueUnionVariant));
  }
#endif

  template <typename = void>
  explicit PROTOBUF_CONSTEXPR BamlValueUnionVariant(::google::protobuf::internal::ConstantInitialized);

  inline BamlValueUnionVariant(const BamlValueUnionVariant& from) : BamlValueUnionVariant(nullptr, from) {}
  inline BamlValueUnionVariant(BamlValueUnionVariant&& from) noexcept
      : BamlValueUnionVariant(nullptr, ::std::move(from)) {}
  inline BamlValueUnionVariant& operator=(const BamlValueUnionVariant& from) {
    CopyFrom(from);
    return *this;
  }
  inline BamlValueUnionVariant& operator=(BamlValueUnionVariant&& from) noexcept {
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

  static const BamlValueUnionVariant& default_instance() {
    return *reinterpret_cast<const BamlValueUnionVariant*>(
        &_BamlValueUnionVariant_default_instance_);
  }
  static constexpr int kIndexInFileMessages = 12;
  friend void swap(BamlValueUnionVariant& a, BamlValueUnionVariant& b) { a.Swap(&b); }
  inline void Swap(BamlValueUnionVariant* PROTOBUF_NONNULL other) {
    if (other == this) return;
    if (::google::protobuf::internal::CanUseInternalSwap(GetArena(), other->GetArena())) {
      InternalSwap(other);
    } else {
      ::google::protobuf::internal::GenericSwap(this, other);
    }
  }
  void UnsafeArenaSwap(BamlValueUnionVariant* PROTOBUF_NONNULL other) {
    if (other == this) return;
    ABSL_DCHECK(GetArena() == other->GetArena());
    InternalSwap(other);
  }

  BamlValueUnionVariant* PROTOBUF_NONNULL New(::google::protobuf::Arena* PROTOBUF_NULLABLE arena = nullptr) const {
    return ::google::protobuf::MessageLite::DefaultConstruct<BamlValueUnionVariant>(arena);
  }
  void CopyFrom(const BamlValueUnionVariant& from);
  void MergeFrom(const BamlValueUnionVariant& from) { BamlValueUnionVariant::MergeImpl(*this, from); }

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
  void InternalSwap(BamlValueUnionVariant* PROTOBUF_NONNULL other);
 private:
  template <typename T>
  friend ::absl::string_view(::google::protobuf::internal::GetAnyMessageName)();
  static ::absl::string_view FullMessageName() { return "baml_bridge.cffi.v1.BamlValueUnionVariant"; }

 protected:
  explicit BamlValueUnionVariant(::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  BamlValueUnionVariant(::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const BamlValueUnionVariant& from);
  BamlValueUnionVariant(
      ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, BamlValueUnionVariant&& from) noexcept
      : BamlValueUnionVariant(arena) {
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
    kValueOptionNameFieldNumber = 5,
    kSelfTypeFieldNumber = 4,
    kValueFieldNumber = 6,
    kIsOptionalFieldNumber = 2,
    kIsSinglePatternFieldNumber = 3,
    kSelectedOptionIndexFieldNumber = 8,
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
  void clear_value_option_name() ;
  const ::std::string& value_option_name() const;
  template <typename Arg_ = const ::std::string&, typename... Args_>
  void set_value_option_name(Arg_&& arg, Args_... args);
  ::std::string* PROTOBUF_NONNULL mutable_value_option_name();
  [[nodiscard]] ::std::string* PROTOBUF_NULLABLE release_value_option_name();
  void set_allocated_value_option_name(::std::string* PROTOBUF_NULLABLE value);

  private:
  const ::std::string& _internal_value_option_name() const;
  PROTOBUF_ALWAYS_INLINE void _internal_set_value_option_name(const ::std::string& value);
  ::std::string* PROTOBUF_NONNULL _internal_mutable_value_option_name();

  public:
  bool has_self_type() const;
  void clear_self_type() ;
  const ::baml_bridge::cffi::v1::BamlTy& self_type() const;
  [[nodiscard]] ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE release_self_type();
  ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL mutable_self_type();
  void set_allocated_self_type(::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE value);
  void unsafe_arena_set_allocated_self_type(::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE value);
  ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE unsafe_arena_release_self_type();

  private:
  const ::baml_bridge::cffi::v1::BamlTy& _internal_self_type() const;
  ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL _internal_mutable_self_type();

  public:
  bool has_value() const;
  void clear_value() ;
  const ::baml_bridge::cffi::v1::BamlOutboundValue& value() const;
  [[nodiscard]] ::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NULLABLE release_value();
  ::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NONNULL mutable_value();
  void set_allocated_value(::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NULLABLE value);
  void unsafe_arena_set_allocated_value(::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NULLABLE value);
  ::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NULLABLE unsafe_arena_release_value();

  private:
  const ::baml_bridge::cffi::v1::BamlOutboundValue& _internal_value() const;
  ::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NONNULL _internal_mutable_value();

  public:
  void clear_is_optional() ;
  bool is_optional() const;
  void set_is_optional(bool value);

  private:
  bool _internal_is_optional() const;
  void _internal_set_is_optional(bool value);

  public:
  void clear_is_single_pattern() ;
  bool is_single_pattern() const;
  void set_is_single_pattern(bool value);

  private:
  bool _internal_is_single_pattern() const;
  void _internal_set_is_single_pattern(bool value);

  public:
  bool has_selected_option_index() const;
  void clear_selected_option_index() ;
  ::uint32_t selected_option_index() const;
  void set_selected_option_index(::uint32_t value);

  private:
  ::uint32_t _internal_selected_option_index() const;
  void _internal_set_selected_option_index(::uint32_t value);

  public:
 private:
  class _Internal;
  friend class ::google::protobuf::internal::TcParser;
  static const ::google::protobuf::internal::TcParseTable<3, 7,
                                   2, 71,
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
        const BamlValueUnionVariant& from_msg);
    ::google::protobuf::internal::HasBits<1> _has_bits_;
    ::google::protobuf::internal::CachedSize _cached_size_;
    ::google::protobuf::internal::ArenaStringPtr name_;
    ::google::protobuf::internal::ArenaStringPtr value_option_name_;
    ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE self_type_;
    ::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NULLABLE value_;
    bool is_optional_;
    bool is_single_pattern_;
    ::uint32_t selected_option_index_;
    PROTOBUF_TSAN_DECLARE_MEMBER
  };
  union { Impl_ _impl_; };
  friend struct ::TableStruct_baml_5fbridge_2fcffi_2fv1_2fbaml_5foutbound_2eproto;
};

extern const ::google::protobuf::internal::ClassDataLite<42> BamlValueUnionVariant_class_data_;

class HostInvocation final : public ::google::protobuf::MessageLite
 {
 public:
  inline HostInvocation() : HostInvocation(nullptr) {}
  ~HostInvocation() PROTOBUF_FINAL;

#if defined(PROTOBUF_CUSTOM_VTABLE)
  void operator delete(HostInvocation* PROTOBUF_NONNULL msg, std::destroying_delete_t) {
    SharedDtor(*msg);
    ::google::protobuf::internal::SizedDelete(msg, sizeof(HostInvocation));
  }
#endif

  template <typename = void>
  explicit PROTOBUF_CONSTEXPR HostInvocation(::google::protobuf::internal::ConstantInitialized);

  inline HostInvocation(const HostInvocation& from) : HostInvocation(nullptr, from) {}
  inline HostInvocation(HostInvocation&& from) noexcept
      : HostInvocation(nullptr, ::std::move(from)) {}
  inline HostInvocation& operator=(const HostInvocation& from) {
    CopyFrom(from);
    return *this;
  }
  inline HostInvocation& operator=(HostInvocation&& from) noexcept {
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

  static const HostInvocation& default_instance() {
    return *reinterpret_cast<const HostInvocation*>(
        &_HostInvocation_default_instance_);
  }
  static constexpr int kIndexInFileMessages = 21;
  friend void swap(HostInvocation& a, HostInvocation& b) { a.Swap(&b); }
  inline void Swap(HostInvocation* PROTOBUF_NONNULL other) {
    if (other == this) return;
    if (::google::protobuf::internal::CanUseInternalSwap(GetArena(), other->GetArena())) {
      InternalSwap(other);
    } else {
      ::google::protobuf::internal::GenericSwap(this, other);
    }
  }
  void UnsafeArenaSwap(HostInvocation* PROTOBUF_NONNULL other) {
    if (other == this) return;
    ABSL_DCHECK(GetArena() == other->GetArena());
    InternalSwap(other);
  }

  HostInvocation* PROTOBUF_NONNULL New(::google::protobuf::Arena* PROTOBUF_NULLABLE arena = nullptr) const {
    return ::google::protobuf::MessageLite::DefaultConstruct<HostInvocation>(arena);
  }
  void CopyFrom(const HostInvocation& from);
  void MergeFrom(const HostInvocation& from) { HostInvocation::MergeImpl(*this, from); }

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
  void InternalSwap(HostInvocation* PROTOBUF_NONNULL other);
 private:
  template <typename T>
  friend ::absl::string_view(::google::protobuf::internal::GetAnyMessageName)();
  static ::absl::string_view FullMessageName() { return "baml_bridge.cffi.v1.HostInvocation"; }

 protected:
  explicit HostInvocation(::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  HostInvocation(::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const HostInvocation& from);
  HostInvocation(
      ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, HostInvocation&& from) noexcept
      : HostInvocation(arena) {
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
    kApplicationArgsFieldNumber = 3,
    kCancelFieldNumber = 6,
    kHostValueKeyFieldNumber = 1,
    kEffectiveStateFieldNumber = 4,
    kHostEnvironmentFieldNumber = 5,
    kDeadlineNsFieldNumber = 7,
    kCallbackIdFieldNumber = 2,
  };
  void clear_application_args() ;
  const ::std::string& application_args() const;
  template <typename Arg_ = const ::std::string&, typename... Args_>
  void set_application_args(Arg_&& arg, Args_... args);
  ::std::string* PROTOBUF_NONNULL mutable_application_args();
  [[nodiscard]] ::std::string* PROTOBUF_NULLABLE release_application_args();
  void set_allocated_application_args(::std::string* PROTOBUF_NULLABLE value);

  private:
  const ::std::string& _internal_application_args() const;
  PROTOBUF_ALWAYS_INLINE void _internal_set_application_args(const ::std::string& value);
  ::std::string* PROTOBUF_NONNULL _internal_mutable_application_args();

  public:
  bool has_cancel() const;
  void clear_cancel() ;
  const ::baml_bridge::cffi::v1::BamlOutboundValue& cancel() const;
  [[nodiscard]] ::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NULLABLE release_cancel();
  ::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NONNULL mutable_cancel();
  void set_allocated_cancel(::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NULLABLE value);
  void unsafe_arena_set_allocated_cancel(::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NULLABLE value);
  ::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NULLABLE unsafe_arena_release_cancel();

  private:
  const ::baml_bridge::cffi::v1::BamlOutboundValue& _internal_cancel() const;
  ::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NONNULL _internal_mutable_cancel();

  public:
  void clear_host_value_key() ;
  ::uint64_t host_value_key() const;
  void set_host_value_key(::uint64_t value);

  private:
  ::uint64_t _internal_host_value_key() const;
  void _internal_set_host_value_key(::uint64_t value);

  public:
  void clear_effective_state() ;
  ::uint64_t effective_state() const;
  void set_effective_state(::uint64_t value);

  private:
  ::uint64_t _internal_effective_state() const;
  void _internal_set_effective_state(::uint64_t value);

  public:
  void clear_host_environment() ;
  ::uint64_t host_environment() const;
  void set_host_environment(::uint64_t value);

  private:
  ::uint64_t _internal_host_environment() const;
  void _internal_set_host_environment(::uint64_t value);

  public:
  bool has_deadline_ns() const;
  void clear_deadline_ns() ;
  ::uint64_t deadline_ns() const;
  void set_deadline_ns(::uint64_t value);

  private:
  ::uint64_t _internal_deadline_ns() const;
  void _internal_set_deadline_ns(::uint64_t value);

  public:
  void clear_callback_id() ;
  ::uint32_t callback_id() const;
  void set_callback_id(::uint32_t value);

  private:
  ::uint32_t _internal_callback_id() const;
  void _internal_set_callback_id(::uint32_t value);

  public:
 private:
  class _Internal;
  friend class ::google::protobuf::internal::TcParser;
  static const ::google::protobuf::internal::TcParseTable<3, 7,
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
        const HostInvocation& from_msg);
    ::google::protobuf::internal::HasBits<1> _has_bits_;
    ::google::protobuf::internal::CachedSize _cached_size_;
    ::google::protobuf::internal::ArenaStringPtr application_args_;
    ::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NULLABLE cancel_;
    ::uint64_t host_value_key_;
    ::uint64_t effective_state_;
    ::uint64_t host_environment_;
    ::uint64_t deadline_ns_;
    ::uint32_t callback_id_;
    PROTOBUF_TSAN_DECLARE_MEMBER
  };
  union { Impl_ _impl_; };
  friend struct ::TableStruct_baml_5fbridge_2fcffi_2fv1_2fbaml_5foutbound_2eproto;
};

extern const ::google::protobuf::internal::ClassDataLite<35> HostInvocation_class_data_;

class BamlToHostArg final : public ::google::protobuf::MessageLite
 {
 public:
  inline BamlToHostArg() : BamlToHostArg(nullptr) {}
  ~BamlToHostArg() PROTOBUF_FINAL;

#if defined(PROTOBUF_CUSTOM_VTABLE)
  void operator delete(BamlToHostArg* PROTOBUF_NONNULL msg, std::destroying_delete_t) {
    SharedDtor(*msg);
    ::google::protobuf::internal::SizedDelete(msg, sizeof(BamlToHostArg));
  }
#endif

  template <typename = void>
  explicit PROTOBUF_CONSTEXPR BamlToHostArg(::google::protobuf::internal::ConstantInitialized);

  inline BamlToHostArg(const BamlToHostArg& from) : BamlToHostArg(nullptr, from) {}
  inline BamlToHostArg(BamlToHostArg&& from) noexcept
      : BamlToHostArg(nullptr, ::std::move(from)) {}
  inline BamlToHostArg& operator=(const BamlToHostArg& from) {
    CopyFrom(from);
    return *this;
  }
  inline BamlToHostArg& operator=(BamlToHostArg&& from) noexcept {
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

  static const BamlToHostArg& default_instance() {
    return *reinterpret_cast<const BamlToHostArg*>(
        &_BamlToHostArg_default_instance_);
  }
  static constexpr int kIndexInFileMessages = 22;
  friend void swap(BamlToHostArg& a, BamlToHostArg& b) { a.Swap(&b); }
  inline void Swap(BamlToHostArg* PROTOBUF_NONNULL other) {
    if (other == this) return;
    if (::google::protobuf::internal::CanUseInternalSwap(GetArena(), other->GetArena())) {
      InternalSwap(other);
    } else {
      ::google::protobuf::internal::GenericSwap(this, other);
    }
  }
  void UnsafeArenaSwap(BamlToHostArg* PROTOBUF_NONNULL other) {
    if (other == this) return;
    ABSL_DCHECK(GetArena() == other->GetArena());
    InternalSwap(other);
  }

  BamlToHostArg* PROTOBUF_NONNULL New(::google::protobuf::Arena* PROTOBUF_NULLABLE arena = nullptr) const {
    return ::google::protobuf::MessageLite::DefaultConstruct<BamlToHostArg>(arena);
  }
  void CopyFrom(const BamlToHostArg& from);
  void MergeFrom(const BamlToHostArg& from) { BamlToHostArg::MergeImpl(*this, from); }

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
  void InternalSwap(BamlToHostArg* PROTOBUF_NONNULL other);
 private:
  template <typename T>
  friend ::absl::string_view(::google::protobuf::internal::GetAnyMessageName)();
  static ::absl::string_view FullMessageName() { return "baml_bridge.cffi.v1.BamlToHostArg"; }

 protected:
  explicit BamlToHostArg(::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  BamlToHostArg(::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const BamlToHostArg& from);
  BamlToHostArg(
      ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, BamlToHostArg&& from) noexcept
      : BamlToHostArg(arena) {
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
    kArgNameFieldNumber = 2,
    kValueFieldNumber = 1,
    kIsOptionalArgFieldNumber = 3,
  };
  void clear_arg_name() ;
  const ::std::string& arg_name() const;
  template <typename Arg_ = const ::std::string&, typename... Args_>
  void set_arg_name(Arg_&& arg, Args_... args);
  ::std::string* PROTOBUF_NONNULL mutable_arg_name();
  [[nodiscard]] ::std::string* PROTOBUF_NULLABLE release_arg_name();
  void set_allocated_arg_name(::std::string* PROTOBUF_NULLABLE value);

  private:
  const ::std::string& _internal_arg_name() const;
  PROTOBUF_ALWAYS_INLINE void _internal_set_arg_name(const ::std::string& value);
  ::std::string* PROTOBUF_NONNULL _internal_mutable_arg_name();

  public:
  bool has_value() const;
  void clear_value() ;
  const ::baml_bridge::cffi::v1::BamlOutboundValue& value() const;
  [[nodiscard]] ::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NULLABLE release_value();
  ::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NONNULL mutable_value();
  void set_allocated_value(::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NULLABLE value);
  void unsafe_arena_set_allocated_value(::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NULLABLE value);
  ::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NULLABLE unsafe_arena_release_value();

  private:
  const ::baml_bridge::cffi::v1::BamlOutboundValue& _internal_value() const;
  ::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NONNULL _internal_mutable_value();

  public:
  void clear_is_optional_arg() ;
  bool is_optional_arg() const;
  void set_is_optional_arg(bool value);

  private:
  bool _internal_is_optional_arg() const;
  void _internal_set_is_optional_arg(bool value);

  public:
 private:
  class _Internal;
  friend class ::google::protobuf::internal::TcParser;
  static const ::google::protobuf::internal::TcParseTable<2, 3,
                                   1, 50,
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
        const BamlToHostArg& from_msg);
    ::google::protobuf::internal::HasBits<1> _has_bits_;
    ::google::protobuf::internal::CachedSize _cached_size_;
    ::google::protobuf::internal::ArenaStringPtr arg_name_;
    ::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NULLABLE value_;
    bool is_optional_arg_;
    PROTOBUF_TSAN_DECLARE_MEMBER
  };
  union { Impl_ _impl_; };
  friend struct ::TableStruct_baml_5fbridge_2fcffi_2fv1_2fbaml_5foutbound_2eproto;
};

extern const ::google::protobuf::internal::ClassDataLite<34> BamlToHostArg_class_data_;

class BamlOutboundPanic final : public ::google::protobuf::MessageLite
 {
 public:
  inline BamlOutboundPanic() : BamlOutboundPanic(nullptr) {}
  ~BamlOutboundPanic() PROTOBUF_FINAL;

#if defined(PROTOBUF_CUSTOM_VTABLE)
  void operator delete(BamlOutboundPanic* PROTOBUF_NONNULL msg, std::destroying_delete_t) {
    SharedDtor(*msg);
    ::google::protobuf::internal::SizedDelete(msg, sizeof(BamlOutboundPanic));
  }
#endif

  template <typename = void>
  explicit PROTOBUF_CONSTEXPR BamlOutboundPanic(::google::protobuf::internal::ConstantInitialized);

  inline BamlOutboundPanic(const BamlOutboundPanic& from) : BamlOutboundPanic(nullptr, from) {}
  inline BamlOutboundPanic(BamlOutboundPanic&& from) noexcept
      : BamlOutboundPanic(nullptr, ::std::move(from)) {}
  inline BamlOutboundPanic& operator=(const BamlOutboundPanic& from) {
    CopyFrom(from);
    return *this;
  }
  inline BamlOutboundPanic& operator=(BamlOutboundPanic&& from) noexcept {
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

  static const BamlOutboundPanic& default_instance() {
    return *reinterpret_cast<const BamlOutboundPanic*>(
        &_BamlOutboundPanic_default_instance_);
  }
  static constexpr int kIndexInFileMessages = 2;
  friend void swap(BamlOutboundPanic& a, BamlOutboundPanic& b) { a.Swap(&b); }
  inline void Swap(BamlOutboundPanic* PROTOBUF_NONNULL other) {
    if (other == this) return;
    if (::google::protobuf::internal::CanUseInternalSwap(GetArena(), other->GetArena())) {
      InternalSwap(other);
    } else {
      ::google::protobuf::internal::GenericSwap(this, other);
    }
  }
  void UnsafeArenaSwap(BamlOutboundPanic* PROTOBUF_NONNULL other) {
    if (other == this) return;
    ABSL_DCHECK(GetArena() == other->GetArena());
    InternalSwap(other);
  }

  BamlOutboundPanic* PROTOBUF_NONNULL New(::google::protobuf::Arena* PROTOBUF_NULLABLE arena = nullptr) const {
    return ::google::protobuf::MessageLite::DefaultConstruct<BamlOutboundPanic>(arena);
  }
  void CopyFrom(const BamlOutboundPanic& from);
  void MergeFrom(const BamlOutboundPanic& from) { BamlOutboundPanic::MergeImpl(*this, from); }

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
  void InternalSwap(BamlOutboundPanic* PROTOBUF_NONNULL other);
 private:
  template <typename T>
  friend ::absl::string_view(::google::protobuf::internal::GetAnyMessageName)();
  static ::absl::string_view FullMessageName() { return "baml_bridge.cffi.v1.BamlOutboundPanic"; }

 protected:
  explicit BamlOutboundPanic(::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  BamlOutboundPanic(::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const BamlOutboundPanic& from);
  BamlOutboundPanic(
      ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, BamlOutboundPanic&& from) noexcept
      : BamlOutboundPanic(arena) {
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
    kTraceFieldNumber = 2,
    kValueFieldNumber = 1,
    kExitCodeFieldNumber = 4,
    kIsExitPanicFieldNumber = 3,
  };
  int trace_size() const;
  private:
  int _internal_trace_size() const;

  public:
  void clear_trace() ;
  const ::std::string& trace(int index) const;
  ::std::string* PROTOBUF_NONNULL mutable_trace(int index);
  template <typename Arg_ = const ::std::string&, typename... Args_>
  void set_trace(int index, Arg_&& value, Args_... args);
  ::std::string* PROTOBUF_NONNULL add_trace();
  template <typename Arg_ = const ::std::string&, typename... Args_>
  void add_trace(Arg_&& value, Args_... args);
  const ::google::protobuf::RepeatedPtrField<::std::string>& trace() const;
  ::google::protobuf::RepeatedPtrField<::std::string>* PROTOBUF_NONNULL mutable_trace();

  private:
  const ::google::protobuf::RepeatedPtrField<::std::string>& _internal_trace() const;
  ::google::protobuf::RepeatedPtrField<::std::string>* PROTOBUF_NONNULL _internal_mutable_trace();

  public:
  bool has_value() const;
  void clear_value() ;
  const ::baml_bridge::cffi::v1::BamlOutboundValue& value() const;
  [[nodiscard]] ::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NULLABLE release_value();
  ::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NONNULL mutable_value();
  void set_allocated_value(::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NULLABLE value);
  void unsafe_arena_set_allocated_value(::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NULLABLE value);
  ::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NULLABLE unsafe_arena_release_value();

  private:
  const ::baml_bridge::cffi::v1::BamlOutboundValue& _internal_value() const;
  ::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NONNULL _internal_mutable_value();

  public:
  void clear_exit_code() ;
  ::int64_t exit_code() const;
  void set_exit_code(::int64_t value);

  private:
  ::int64_t _internal_exit_code() const;
  void _internal_set_exit_code(::int64_t value);

  public:
  void clear_is_exit_panic() ;
  bool is_exit_panic() const;
  void set_is_exit_panic(bool value);

  private:
  bool _internal_is_exit_panic() const;
  void _internal_set_is_exit_panic(bool value);

  public:
 private:
  class _Internal;
  friend class ::google::protobuf::internal::TcParser;
  static const ::google::protobuf::internal::TcParseTable<2, 4,
                                   1, 51,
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
        const BamlOutboundPanic& from_msg);
    ::google::protobuf::internal::HasBits<1> _has_bits_;
    ::google::protobuf::internal::CachedSize _cached_size_;
    ::google::protobuf::RepeatedPtrField<::std::string> trace_;
    ::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NULLABLE value_;
    ::int64_t exit_code_;
    bool is_exit_panic_;
    PROTOBUF_TSAN_DECLARE_MEMBER
  };
  union { Impl_ _impl_; };
  friend struct ::TableStruct_baml_5fbridge_2fcffi_2fv1_2fbaml_5foutbound_2eproto;
};

extern const ::google::protobuf::internal::ClassDataLite<38> BamlOutboundPanic_class_data_;

class BamlOutboundError final : public ::google::protobuf::MessageLite
 {
 public:
  inline BamlOutboundError() : BamlOutboundError(nullptr) {}
  ~BamlOutboundError() PROTOBUF_FINAL;

#if defined(PROTOBUF_CUSTOM_VTABLE)
  void operator delete(BamlOutboundError* PROTOBUF_NONNULL msg, std::destroying_delete_t) {
    SharedDtor(*msg);
    ::google::protobuf::internal::SizedDelete(msg, sizeof(BamlOutboundError));
  }
#endif

  template <typename = void>
  explicit PROTOBUF_CONSTEXPR BamlOutboundError(::google::protobuf::internal::ConstantInitialized);

  inline BamlOutboundError(const BamlOutboundError& from) : BamlOutboundError(nullptr, from) {}
  inline BamlOutboundError(BamlOutboundError&& from) noexcept
      : BamlOutboundError(nullptr, ::std::move(from)) {}
  inline BamlOutboundError& operator=(const BamlOutboundError& from) {
    CopyFrom(from);
    return *this;
  }
  inline BamlOutboundError& operator=(BamlOutboundError&& from) noexcept {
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

  static const BamlOutboundError& default_instance() {
    return *reinterpret_cast<const BamlOutboundError*>(
        &_BamlOutboundError_default_instance_);
  }
  static constexpr int kIndexInFileMessages = 1;
  friend void swap(BamlOutboundError& a, BamlOutboundError& b) { a.Swap(&b); }
  inline void Swap(BamlOutboundError* PROTOBUF_NONNULL other) {
    if (other == this) return;
    if (::google::protobuf::internal::CanUseInternalSwap(GetArena(), other->GetArena())) {
      InternalSwap(other);
    } else {
      ::google::protobuf::internal::GenericSwap(this, other);
    }
  }
  void UnsafeArenaSwap(BamlOutboundError* PROTOBUF_NONNULL other) {
    if (other == this) return;
    ABSL_DCHECK(GetArena() == other->GetArena());
    InternalSwap(other);
  }

  BamlOutboundError* PROTOBUF_NONNULL New(::google::protobuf::Arena* PROTOBUF_NULLABLE arena = nullptr) const {
    return ::google::protobuf::MessageLite::DefaultConstruct<BamlOutboundError>(arena);
  }
  void CopyFrom(const BamlOutboundError& from);
  void MergeFrom(const BamlOutboundError& from) { BamlOutboundError::MergeImpl(*this, from); }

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
  void InternalSwap(BamlOutboundError* PROTOBUF_NONNULL other);
 private:
  template <typename T>
  friend ::absl::string_view(::google::protobuf::internal::GetAnyMessageName)();
  static ::absl::string_view FullMessageName() { return "baml_bridge.cffi.v1.BamlOutboundError"; }

 protected:
  explicit BamlOutboundError(::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  BamlOutboundError(::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const BamlOutboundError& from);
  BamlOutboundError(
      ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, BamlOutboundError&& from) noexcept
      : BamlOutboundError(arena) {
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
    kTraceFieldNumber = 2,
    kValueFieldNumber = 1,
  };
  int trace_size() const;
  private:
  int _internal_trace_size() const;

  public:
  void clear_trace() ;
  const ::std::string& trace(int index) const;
  ::std::string* PROTOBUF_NONNULL mutable_trace(int index);
  template <typename Arg_ = const ::std::string&, typename... Args_>
  void set_trace(int index, Arg_&& value, Args_... args);
  ::std::string* PROTOBUF_NONNULL add_trace();
  template <typename Arg_ = const ::std::string&, typename... Args_>
  void add_trace(Arg_&& value, Args_... args);
  const ::google::protobuf::RepeatedPtrField<::std::string>& trace() const;
  ::google::protobuf::RepeatedPtrField<::std::string>* PROTOBUF_NONNULL mutable_trace();

  private:
  const ::google::protobuf::RepeatedPtrField<::std::string>& _internal_trace() const;
  ::google::protobuf::RepeatedPtrField<::std::string>* PROTOBUF_NONNULL _internal_mutable_trace();

  public:
  bool has_value() const;
  void clear_value() ;
  const ::baml_bridge::cffi::v1::BamlOutboundValue& value() const;
  [[nodiscard]] ::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NULLABLE release_value();
  ::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NONNULL mutable_value();
  void set_allocated_value(::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NULLABLE value);
  void unsafe_arena_set_allocated_value(::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NULLABLE value);
  ::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NULLABLE unsafe_arena_release_value();

  private:
  const ::baml_bridge::cffi::v1::BamlOutboundValue& _internal_value() const;
  ::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NONNULL _internal_mutable_value();

  public:
 private:
  class _Internal;
  friend class ::google::protobuf::internal::TcParser;
  static const ::google::protobuf::internal::TcParseTable<1, 2,
                                   1, 51,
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
        const BamlOutboundError& from_msg);
    ::google::protobuf::internal::HasBits<1> _has_bits_;
    ::google::protobuf::internal::CachedSize _cached_size_;
    ::google::protobuf::RepeatedPtrField<::std::string> trace_;
    ::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NULLABLE value_;
    PROTOBUF_TSAN_DECLARE_MEMBER
  };
  union { Impl_ _impl_; };
  friend struct ::TableStruct_baml_5fbridge_2fcffi_2fv1_2fbaml_5foutbound_2eproto;
};

extern const ::google::protobuf::internal::ClassDataLite<38> BamlOutboundError_class_data_;

class BamlToHostCall final : public ::google::protobuf::MessageLite
 {
 public:
  inline BamlToHostCall() : BamlToHostCall(nullptr) {}
  ~BamlToHostCall() PROTOBUF_FINAL;

#if defined(PROTOBUF_CUSTOM_VTABLE)
  void operator delete(BamlToHostCall* PROTOBUF_NONNULL msg, std::destroying_delete_t) {
    SharedDtor(*msg);
    ::google::protobuf::internal::SizedDelete(msg, sizeof(BamlToHostCall));
  }
#endif

  template <typename = void>
  explicit PROTOBUF_CONSTEXPR BamlToHostCall(::google::protobuf::internal::ConstantInitialized);

  inline BamlToHostCall(const BamlToHostCall& from) : BamlToHostCall(nullptr, from) {}
  inline BamlToHostCall(BamlToHostCall&& from) noexcept
      : BamlToHostCall(nullptr, ::std::move(from)) {}
  inline BamlToHostCall& operator=(const BamlToHostCall& from) {
    CopyFrom(from);
    return *this;
  }
  inline BamlToHostCall& operator=(BamlToHostCall&& from) noexcept {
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

  static const BamlToHostCall& default_instance() {
    return *reinterpret_cast<const BamlToHostCall*>(
        &_BamlToHostCall_default_instance_);
  }
  static constexpr int kIndexInFileMessages = 20;
  friend void swap(BamlToHostCall& a, BamlToHostCall& b) { a.Swap(&b); }
  inline void Swap(BamlToHostCall* PROTOBUF_NONNULL other) {
    if (other == this) return;
    if (::google::protobuf::internal::CanUseInternalSwap(GetArena(), other->GetArena())) {
      InternalSwap(other);
    } else {
      ::google::protobuf::internal::GenericSwap(this, other);
    }
  }
  void UnsafeArenaSwap(BamlToHostCall* PROTOBUF_NONNULL other) {
    if (other == this) return;
    ABSL_DCHECK(GetArena() == other->GetArena());
    InternalSwap(other);
  }

  BamlToHostCall* PROTOBUF_NONNULL New(::google::protobuf::Arena* PROTOBUF_NULLABLE arena = nullptr) const {
    return ::google::protobuf::MessageLite::DefaultConstruct<BamlToHostCall>(arena);
  }
  void CopyFrom(const BamlToHostCall& from);
  void MergeFrom(const BamlToHostCall& from) { BamlToHostCall::MergeImpl(*this, from); }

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
  void InternalSwap(BamlToHostCall* PROTOBUF_NONNULL other);
 private:
  template <typename T>
  friend ::absl::string_view(::google::protobuf::internal::GetAnyMessageName)();
  static ::absl::string_view FullMessageName() { return "baml_bridge.cffi.v1.BamlToHostCall"; }

 protected:
  explicit BamlToHostCall(::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  BamlToHostCall(::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const BamlToHostCall& from);
  BamlToHostCall(
      ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, BamlToHostCall&& from) noexcept
      : BamlToHostCall(arena) {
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
    kArgsFieldNumber = 1,
  };
  int args_size() const;
  private:
  int _internal_args_size() const;

  public:
  void clear_args() ;
  ::baml_bridge::cffi::v1::BamlToHostArg* PROTOBUF_NONNULL mutable_args(int index);
  ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlToHostArg>* PROTOBUF_NONNULL mutable_args();

  private:
  const ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlToHostArg>& _internal_args() const;
  ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlToHostArg>* PROTOBUF_NONNULL _internal_mutable_args();
  public:
  const ::baml_bridge::cffi::v1::BamlToHostArg& args(int index) const;
  ::baml_bridge::cffi::v1::BamlToHostArg* PROTOBUF_NONNULL add_args();
  const ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlToHostArg>& args() const;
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
        const BamlToHostCall& from_msg);
    ::google::protobuf::RepeatedPtrField< ::baml_bridge::cffi::v1::BamlToHostArg > args_;
    ::google::protobuf::internal::CachedSize _cached_size_;
    PROTOBUF_TSAN_DECLARE_MEMBER
  };
  union { Impl_ _impl_; };
  friend struct ::TableStruct_baml_5fbridge_2fcffi_2fv1_2fbaml_5foutbound_2eproto;
};

extern const ::google::protobuf::internal::ClassDataLite<35> BamlToHostCall_class_data_;

class BamlOutboundResult final : public ::google::protobuf::MessageLite
 {
 public:
  inline BamlOutboundResult() : BamlOutboundResult(nullptr) {}
  ~BamlOutboundResult() PROTOBUF_FINAL;

#if defined(PROTOBUF_CUSTOM_VTABLE)
  void operator delete(BamlOutboundResult* PROTOBUF_NONNULL msg, std::destroying_delete_t) {
    SharedDtor(*msg);
    ::google::protobuf::internal::SizedDelete(msg, sizeof(BamlOutboundResult));
  }
#endif

  template <typename = void>
  explicit PROTOBUF_CONSTEXPR BamlOutboundResult(::google::protobuf::internal::ConstantInitialized);

  inline BamlOutboundResult(const BamlOutboundResult& from) : BamlOutboundResult(nullptr, from) {}
  inline BamlOutboundResult(BamlOutboundResult&& from) noexcept
      : BamlOutboundResult(nullptr, ::std::move(from)) {}
  inline BamlOutboundResult& operator=(const BamlOutboundResult& from) {
    CopyFrom(from);
    return *this;
  }
  inline BamlOutboundResult& operator=(BamlOutboundResult&& from) noexcept {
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

  static const BamlOutboundResult& default_instance() {
    return *reinterpret_cast<const BamlOutboundResult*>(
        &_BamlOutboundResult_default_instance_);
  }
  enum ResultCase {
    kOk = 1,
    kError = 2,
    kPanic = 3,
    RESULT_NOT_SET = 0,
  };
  static constexpr int kIndexInFileMessages = 0;
  friend void swap(BamlOutboundResult& a, BamlOutboundResult& b) { a.Swap(&b); }
  inline void Swap(BamlOutboundResult* PROTOBUF_NONNULL other) {
    if (other == this) return;
    if (::google::protobuf::internal::CanUseInternalSwap(GetArena(), other->GetArena())) {
      InternalSwap(other);
    } else {
      ::google::protobuf::internal::GenericSwap(this, other);
    }
  }
  void UnsafeArenaSwap(BamlOutboundResult* PROTOBUF_NONNULL other) {
    if (other == this) return;
    ABSL_DCHECK(GetArena() == other->GetArena());
    InternalSwap(other);
  }

  BamlOutboundResult* PROTOBUF_NONNULL New(::google::protobuf::Arena* PROTOBUF_NULLABLE arena = nullptr) const {
    return ::google::protobuf::MessageLite::DefaultConstruct<BamlOutboundResult>(arena);
  }
  void CopyFrom(const BamlOutboundResult& from);
  void MergeFrom(const BamlOutboundResult& from) { BamlOutboundResult::MergeImpl(*this, from); }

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
  void InternalSwap(BamlOutboundResult* PROTOBUF_NONNULL other);
 private:
  template <typename T>
  friend ::absl::string_view(::google::protobuf::internal::GetAnyMessageName)();
  static ::absl::string_view FullMessageName() { return "baml_bridge.cffi.v1.BamlOutboundResult"; }

 protected:
  explicit BamlOutboundResult(::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  BamlOutboundResult(::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const BamlOutboundResult& from);
  BamlOutboundResult(
      ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, BamlOutboundResult&& from) noexcept
      : BamlOutboundResult(arena) {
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
    kOkFieldNumber = 1,
    kErrorFieldNumber = 2,
    kPanicFieldNumber = 3,
  };
  bool has_ok() const;
  private:
  bool _internal_has_ok() const;

  public:
  void clear_ok() ;
  const ::baml_bridge::cffi::v1::BamlOutboundValue& ok() const;
  [[nodiscard]] ::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NULLABLE release_ok();
  ::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NONNULL mutable_ok();
  void set_allocated_ok(::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NULLABLE value);
  void unsafe_arena_set_allocated_ok(::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NULLABLE value);
  ::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NULLABLE unsafe_arena_release_ok();

  private:
  const ::baml_bridge::cffi::v1::BamlOutboundValue& _internal_ok() const;
  ::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NONNULL _internal_mutable_ok();

  public:
  bool has_error() const;
  private:
  bool _internal_has_error() const;

  public:
  void clear_error() ;
  const ::baml_bridge::cffi::v1::BamlOutboundError& error() const;
  [[nodiscard]] ::baml_bridge::cffi::v1::BamlOutboundError* PROTOBUF_NULLABLE release_error();
  ::baml_bridge::cffi::v1::BamlOutboundError* PROTOBUF_NONNULL mutable_error();
  void set_allocated_error(::baml_bridge::cffi::v1::BamlOutboundError* PROTOBUF_NULLABLE value);
  void unsafe_arena_set_allocated_error(::baml_bridge::cffi::v1::BamlOutboundError* PROTOBUF_NULLABLE value);
  ::baml_bridge::cffi::v1::BamlOutboundError* PROTOBUF_NULLABLE unsafe_arena_release_error();

  private:
  const ::baml_bridge::cffi::v1::BamlOutboundError& _internal_error() const;
  ::baml_bridge::cffi::v1::BamlOutboundError* PROTOBUF_NONNULL _internal_mutable_error();

  public:
  bool has_panic() const;
  private:
  bool _internal_has_panic() const;

  public:
  void clear_panic() ;
  const ::baml_bridge::cffi::v1::BamlOutboundPanic& panic() const;
  [[nodiscard]] ::baml_bridge::cffi::v1::BamlOutboundPanic* PROTOBUF_NULLABLE release_panic();
  ::baml_bridge::cffi::v1::BamlOutboundPanic* PROTOBUF_NONNULL mutable_panic();
  void set_allocated_panic(::baml_bridge::cffi::v1::BamlOutboundPanic* PROTOBUF_NULLABLE value);
  void unsafe_arena_set_allocated_panic(::baml_bridge::cffi::v1::BamlOutboundPanic* PROTOBUF_NULLABLE value);
  ::baml_bridge::cffi::v1::BamlOutboundPanic* PROTOBUF_NULLABLE unsafe_arena_release_panic();

  private:
  const ::baml_bridge::cffi::v1::BamlOutboundPanic& _internal_panic() const;
  ::baml_bridge::cffi::v1::BamlOutboundPanic* PROTOBUF_NONNULL _internal_mutable_panic();

  public:
  void clear_result();
  ResultCase result_case() const;
 private:
  class _Internal;
  void set_has_ok();
  void set_has_error();
  void set_has_panic();
  inline bool has_result() const;
  inline void clear_has_result();
  friend class ::google::protobuf::internal::TcParser;
  static const ::google::protobuf::internal::TcParseTable<0, 3,
                                   3, 0,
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
        const BamlOutboundResult& from_msg);
    union ResultUnion {
      constexpr ResultUnion() : _constinit_{} {}
      ::google::protobuf::internal::ConstantInitialized _constinit_;
      ::google::protobuf::MessageLite* PROTOBUF_NULLABLE ok_;
      ::google::protobuf::MessageLite* PROTOBUF_NULLABLE error_;
      ::google::protobuf::MessageLite* PROTOBUF_NULLABLE panic_;
    } result_;
    ::google::protobuf::internal::CachedSize _cached_size_;
    ::uint32_t _oneof_case_[1];
    PROTOBUF_TSAN_DECLARE_MEMBER
  };
  union { Impl_ _impl_; };
  friend struct ::TableStruct_baml_5fbridge_2fcffi_2fv1_2fbaml_5foutbound_2eproto;
};

extern const ::google::protobuf::internal::ClassDataLite<39> BamlOutboundResult_class_data_;

#ifdef __GNUC__
#pragma GCC diagnostic push
#pragma GCC diagnostic ignored "-Wstrict-aliasing"
#endif

inline bool BamlOutboundResult::has_ok() const {
  return result_case() == kOk;
}
inline bool BamlOutboundResult::_internal_has_ok() const {
  return result_case() == kOk;
}
inline void BamlOutboundResult::set_has_ok() {
  _impl_._oneof_case_[0] = kOk;
}
inline void BamlOutboundResult::clear_ok() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (result_case() == kOk) {
    if (GetArena() == nullptr) {
      delete _impl_.result_.ok_;
    } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
      if (_impl_.result_.ok_ != nullptr) {
        _impl_.result_.ok_->Clear();
      }
    }
    clear_has_result();
  }
}
inline ::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NULLABLE BamlOutboundResult::release_ok() {
  if (result_case() == kOk) {
    clear_has_result();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::BamlOutboundValue*>(_impl_.result_.ok_);
    if (GetArena() != nullptr) {
      temp = ::google::protobuf::internal::DuplicateIfNonNull(temp);
    }
    _impl_.result_.ok_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline const ::baml_bridge::cffi::v1::BamlOutboundValue& BamlOutboundResult::_internal_ok() const {
  return result_case() == kOk ? *reinterpret_cast<::baml_bridge::cffi::v1::BamlOutboundValue*>(_impl_.result_.ok_) : reinterpret_cast<::baml_bridge::cffi::v1::BamlOutboundValue&>(::baml_bridge::cffi::v1::_BamlOutboundValue_default_instance_);
}
inline const ::baml_bridge::cffi::v1::BamlOutboundValue& BamlOutboundResult::ok() const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_ok();
}
inline ::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NULLABLE BamlOutboundResult::unsafe_arena_release_ok() {
  if (result_case() == kOk) {
    clear_has_result();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::BamlOutboundValue*>(_impl_.result_.ok_);
    _impl_.result_.ok_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline void BamlOutboundResult::unsafe_arena_set_allocated_ok(
    ::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NULLABLE value) {
  clear_result();
  if (value) {
    set_has_ok();
    _impl_.result_.ok_ = reinterpret_cast<::google::protobuf::MessageLite*>(value);
  }
}
inline ::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NONNULL BamlOutboundResult::_internal_mutable_ok() {
  if (result_case() != kOk) {
    clear_result();
    set_has_ok();
    _impl_.result_.ok_ = reinterpret_cast<::google::protobuf::MessageLite*>(
        ::google::protobuf::MessageLite::DefaultConstruct<::baml_bridge::cffi::v1::BamlOutboundValue>(GetArena()));
  }
  return reinterpret_cast<::baml_bridge::cffi::v1::BamlOutboundValue*>(_impl_.result_.ok_);
}
inline ::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NONNULL BamlOutboundResult::mutable_ok()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::baml_bridge::cffi::v1::BamlOutboundValue* _msg = _internal_mutable_ok();
  return _msg;
}

inline bool BamlOutboundResult::has_error() const {
  return result_case() == kError;
}
inline bool BamlOutboundResult::_internal_has_error() const {
  return result_case() == kError;
}
inline void BamlOutboundResult::set_has_error() {
  _impl_._oneof_case_[0] = kError;
}
inline void BamlOutboundResult::clear_error() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (result_case() == kError) {
    if (GetArena() == nullptr) {
      delete _impl_.result_.error_;
    } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
      if (_impl_.result_.error_ != nullptr) {
        _impl_.result_.error_->Clear();
      }
    }
    clear_has_result();
  }
}
inline ::baml_bridge::cffi::v1::BamlOutboundError* PROTOBUF_NULLABLE BamlOutboundResult::release_error() {
  if (result_case() == kError) {
    clear_has_result();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::BamlOutboundError*>(_impl_.result_.error_);
    if (GetArena() != nullptr) {
      temp = ::google::protobuf::internal::DuplicateIfNonNull(temp);
    }
    _impl_.result_.error_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline const ::baml_bridge::cffi::v1::BamlOutboundError& BamlOutboundResult::_internal_error() const {
  return result_case() == kError ? *reinterpret_cast<::baml_bridge::cffi::v1::BamlOutboundError*>(_impl_.result_.error_) : reinterpret_cast<::baml_bridge::cffi::v1::BamlOutboundError&>(::baml_bridge::cffi::v1::_BamlOutboundError_default_instance_);
}
inline const ::baml_bridge::cffi::v1::BamlOutboundError& BamlOutboundResult::error() const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_error();
}
inline ::baml_bridge::cffi::v1::BamlOutboundError* PROTOBUF_NULLABLE BamlOutboundResult::unsafe_arena_release_error() {
  if (result_case() == kError) {
    clear_has_result();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::BamlOutboundError*>(_impl_.result_.error_);
    _impl_.result_.error_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline void BamlOutboundResult::unsafe_arena_set_allocated_error(
    ::baml_bridge::cffi::v1::BamlOutboundError* PROTOBUF_NULLABLE value) {
  clear_result();
  if (value) {
    set_has_error();
    _impl_.result_.error_ = reinterpret_cast<::google::protobuf::MessageLite*>(value);
  }
}
inline ::baml_bridge::cffi::v1::BamlOutboundError* PROTOBUF_NONNULL BamlOutboundResult::_internal_mutable_error() {
  if (result_case() != kError) {
    clear_result();
    set_has_error();
    _impl_.result_.error_ = reinterpret_cast<::google::protobuf::MessageLite*>(
        ::google::protobuf::MessageLite::DefaultConstruct<::baml_bridge::cffi::v1::BamlOutboundError>(GetArena()));
  }
  return reinterpret_cast<::baml_bridge::cffi::v1::BamlOutboundError*>(_impl_.result_.error_);
}
inline ::baml_bridge::cffi::v1::BamlOutboundError* PROTOBUF_NONNULL BamlOutboundResult::mutable_error()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::baml_bridge::cffi::v1::BamlOutboundError* _msg = _internal_mutable_error();
  return _msg;
}

inline bool BamlOutboundResult::has_panic() const {
  return result_case() == kPanic;
}
inline bool BamlOutboundResult::_internal_has_panic() const {
  return result_case() == kPanic;
}
inline void BamlOutboundResult::set_has_panic() {
  _impl_._oneof_case_[0] = kPanic;
}
inline void BamlOutboundResult::clear_panic() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (result_case() == kPanic) {
    if (GetArena() == nullptr) {
      delete _impl_.result_.panic_;
    } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
      if (_impl_.result_.panic_ != nullptr) {
        _impl_.result_.panic_->Clear();
      }
    }
    clear_has_result();
  }
}
inline ::baml_bridge::cffi::v1::BamlOutboundPanic* PROTOBUF_NULLABLE BamlOutboundResult::release_panic() {
  if (result_case() == kPanic) {
    clear_has_result();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::BamlOutboundPanic*>(_impl_.result_.panic_);
    if (GetArena() != nullptr) {
      temp = ::google::protobuf::internal::DuplicateIfNonNull(temp);
    }
    _impl_.result_.panic_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline const ::baml_bridge::cffi::v1::BamlOutboundPanic& BamlOutboundResult::_internal_panic() const {
  return result_case() == kPanic ? *reinterpret_cast<::baml_bridge::cffi::v1::BamlOutboundPanic*>(_impl_.result_.panic_) : reinterpret_cast<::baml_bridge::cffi::v1::BamlOutboundPanic&>(::baml_bridge::cffi::v1::_BamlOutboundPanic_default_instance_);
}
inline const ::baml_bridge::cffi::v1::BamlOutboundPanic& BamlOutboundResult::panic() const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_panic();
}
inline ::baml_bridge::cffi::v1::BamlOutboundPanic* PROTOBUF_NULLABLE BamlOutboundResult::unsafe_arena_release_panic() {
  if (result_case() == kPanic) {
    clear_has_result();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::BamlOutboundPanic*>(_impl_.result_.panic_);
    _impl_.result_.panic_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline void BamlOutboundResult::unsafe_arena_set_allocated_panic(
    ::baml_bridge::cffi::v1::BamlOutboundPanic* PROTOBUF_NULLABLE value) {
  clear_result();
  if (value) {
    set_has_panic();
    _impl_.result_.panic_ = reinterpret_cast<::google::protobuf::MessageLite*>(value);
  }
}
inline ::baml_bridge::cffi::v1::BamlOutboundPanic* PROTOBUF_NONNULL BamlOutboundResult::_internal_mutable_panic() {
  if (result_case() != kPanic) {
    clear_result();
    set_has_panic();
    _impl_.result_.panic_ = reinterpret_cast<::google::protobuf::MessageLite*>(
        ::google::protobuf::MessageLite::DefaultConstruct<::baml_bridge::cffi::v1::BamlOutboundPanic>(GetArena()));
  }
  return reinterpret_cast<::baml_bridge::cffi::v1::BamlOutboundPanic*>(_impl_.result_.panic_);
}
inline ::baml_bridge::cffi::v1::BamlOutboundPanic* PROTOBUF_NONNULL BamlOutboundResult::mutable_panic()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::baml_bridge::cffi::v1::BamlOutboundPanic* _msg = _internal_mutable_panic();
  return _msg;
}

inline bool BamlOutboundResult::has_result() const {
  return result_case() != RESULT_NOT_SET;
}
inline void BamlOutboundResult::clear_has_result() {
  _impl_._oneof_case_[0] = RESULT_NOT_SET;
}
inline BamlOutboundResult::ResultCase BamlOutboundResult::result_case() const {
  return BamlOutboundResult::ResultCase(_impl_._oneof_case_[0]);
}

inline bool BamlOutboundError::has_value() const {
  bool value = (_impl_._has_bits_[0] & 0x00000001u) != 0;
  PROTOBUF_ASSUME(!value || _impl_.value_ != nullptr);
  return value;
}
inline void BamlOutboundError::clear_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (_impl_.value_ != nullptr) _impl_.value_->Clear();
  _impl_._has_bits_[0] &= ~0x00000001u;
}
inline const ::baml_bridge::cffi::v1::BamlOutboundValue& BamlOutboundError::_internal_value() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  const ::baml_bridge::cffi::v1::BamlOutboundValue* p = _impl_.value_;
  return p != nullptr ? *p : reinterpret_cast<const ::baml_bridge::cffi::v1::BamlOutboundValue&>(::baml_bridge::cffi::v1::_BamlOutboundValue_default_instance_);
}
inline const ::baml_bridge::cffi::v1::BamlOutboundValue& BamlOutboundError::value() const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_value();
}
inline void BamlOutboundError::unsafe_arena_set_allocated_value(
    ::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NULLABLE value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (GetArena() == nullptr) {
    delete reinterpret_cast<::google::protobuf::MessageLite*>(_impl_.value_);
  }
  _impl_.value_ = reinterpret_cast<::baml_bridge::cffi::v1::BamlOutboundValue*>(value);
  if (value != nullptr) {
    _impl_._has_bits_[0] |= 0x00000001u;
  } else {
    _impl_._has_bits_[0] &= ~0x00000001u;
  }
}
inline ::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NULLABLE BamlOutboundError::release_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);

  _impl_._has_bits_[0] &= ~0x00000001u;
  ::baml_bridge::cffi::v1::BamlOutboundValue* released = _impl_.value_;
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
inline ::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NULLABLE BamlOutboundError::unsafe_arena_release_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);

  _impl_._has_bits_[0] &= ~0x00000001u;
  ::baml_bridge::cffi::v1::BamlOutboundValue* temp = _impl_.value_;
  _impl_.value_ = nullptr;
  return temp;
}
inline ::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NONNULL BamlOutboundError::_internal_mutable_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (_impl_.value_ == nullptr) {
    auto* p = ::google::protobuf::MessageLite::DefaultConstruct<::baml_bridge::cffi::v1::BamlOutboundValue>(GetArena());
    _impl_.value_ = reinterpret_cast<::baml_bridge::cffi::v1::BamlOutboundValue*>(p);
  }
  return _impl_.value_;
}
inline ::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NONNULL BamlOutboundError::mutable_value()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  _impl_._has_bits_[0] |= 0x00000001u;
  ::baml_bridge::cffi::v1::BamlOutboundValue* _msg = _internal_mutable_value();
  return _msg;
}
inline void BamlOutboundError::set_allocated_value(::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NULLABLE value) {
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

  _impl_.value_ = reinterpret_cast<::baml_bridge::cffi::v1::BamlOutboundValue*>(value);
}

inline int BamlOutboundError::_internal_trace_size() const {
  return _internal_trace().size();
}
inline int BamlOutboundError::trace_size() const {
  return _internal_trace_size();
}
inline void BamlOutboundError::clear_trace() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.trace_.Clear();
}
inline ::std::string* PROTOBUF_NONNULL BamlOutboundError::add_trace()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::std::string* _s = _internal_mutable_trace()->Add();
  return _s;
}
inline const ::std::string& BamlOutboundError::trace(int index) const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_trace().Get(index);
}
inline ::std::string* PROTOBUF_NONNULL BamlOutboundError::mutable_trace(int index)
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_mutable_trace()->Mutable(index);
}
template <typename Arg_, typename... Args_>
inline void BamlOutboundError::set_trace(int index, Arg_&& value, Args_... args) {
  ::google::protobuf::internal::AssignToString(*_internal_mutable_trace()->Mutable(index), ::std::forward<Arg_>(value),
                        args... );
}
template <typename Arg_, typename... Args_>
inline void BamlOutboundError::add_trace(Arg_&& value, Args_... args) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::google::protobuf::internal::AddToRepeatedPtrField(*_internal_mutable_trace(),
                               ::std::forward<Arg_>(value),
                               args... );
}
inline const ::google::protobuf::RepeatedPtrField<::std::string>& BamlOutboundError::trace()
    const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_trace();
}
inline ::google::protobuf::RepeatedPtrField<::std::string>* PROTOBUF_NONNULL
BamlOutboundError::mutable_trace() ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  return _internal_mutable_trace();
}
inline const ::google::protobuf::RepeatedPtrField<::std::string>&
BamlOutboundError::_internal_trace() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return _impl_.trace_;
}
inline ::google::protobuf::RepeatedPtrField<::std::string>* PROTOBUF_NONNULL
BamlOutboundError::_internal_mutable_trace() {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return &_impl_.trace_;
}

inline bool BamlOutboundPanic::has_value() const {
  bool value = (_impl_._has_bits_[0] & 0x00000001u) != 0;
  PROTOBUF_ASSUME(!value || _impl_.value_ != nullptr);
  return value;
}
inline void BamlOutboundPanic::clear_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (_impl_.value_ != nullptr) _impl_.value_->Clear();
  _impl_._has_bits_[0] &= ~0x00000001u;
}
inline const ::baml_bridge::cffi::v1::BamlOutboundValue& BamlOutboundPanic::_internal_value() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  const ::baml_bridge::cffi::v1::BamlOutboundValue* p = _impl_.value_;
  return p != nullptr ? *p : reinterpret_cast<const ::baml_bridge::cffi::v1::BamlOutboundValue&>(::baml_bridge::cffi::v1::_BamlOutboundValue_default_instance_);
}
inline const ::baml_bridge::cffi::v1::BamlOutboundValue& BamlOutboundPanic::value() const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_value();
}
inline void BamlOutboundPanic::unsafe_arena_set_allocated_value(
    ::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NULLABLE value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (GetArena() == nullptr) {
    delete reinterpret_cast<::google::protobuf::MessageLite*>(_impl_.value_);
  }
  _impl_.value_ = reinterpret_cast<::baml_bridge::cffi::v1::BamlOutboundValue*>(value);
  if (value != nullptr) {
    _impl_._has_bits_[0] |= 0x00000001u;
  } else {
    _impl_._has_bits_[0] &= ~0x00000001u;
  }
}
inline ::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NULLABLE BamlOutboundPanic::release_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);

  _impl_._has_bits_[0] &= ~0x00000001u;
  ::baml_bridge::cffi::v1::BamlOutboundValue* released = _impl_.value_;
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
inline ::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NULLABLE BamlOutboundPanic::unsafe_arena_release_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);

  _impl_._has_bits_[0] &= ~0x00000001u;
  ::baml_bridge::cffi::v1::BamlOutboundValue* temp = _impl_.value_;
  _impl_.value_ = nullptr;
  return temp;
}
inline ::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NONNULL BamlOutboundPanic::_internal_mutable_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (_impl_.value_ == nullptr) {
    auto* p = ::google::protobuf::MessageLite::DefaultConstruct<::baml_bridge::cffi::v1::BamlOutboundValue>(GetArena());
    _impl_.value_ = reinterpret_cast<::baml_bridge::cffi::v1::BamlOutboundValue*>(p);
  }
  return _impl_.value_;
}
inline ::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NONNULL BamlOutboundPanic::mutable_value()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  _impl_._has_bits_[0] |= 0x00000001u;
  ::baml_bridge::cffi::v1::BamlOutboundValue* _msg = _internal_mutable_value();
  return _msg;
}
inline void BamlOutboundPanic::set_allocated_value(::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NULLABLE value) {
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

  _impl_.value_ = reinterpret_cast<::baml_bridge::cffi::v1::BamlOutboundValue*>(value);
}

inline int BamlOutboundPanic::_internal_trace_size() const {
  return _internal_trace().size();
}
inline int BamlOutboundPanic::trace_size() const {
  return _internal_trace_size();
}
inline void BamlOutboundPanic::clear_trace() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.trace_.Clear();
}
inline ::std::string* PROTOBUF_NONNULL BamlOutboundPanic::add_trace()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::std::string* _s = _internal_mutable_trace()->Add();
  return _s;
}
inline const ::std::string& BamlOutboundPanic::trace(int index) const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_trace().Get(index);
}
inline ::std::string* PROTOBUF_NONNULL BamlOutboundPanic::mutable_trace(int index)
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_mutable_trace()->Mutable(index);
}
template <typename Arg_, typename... Args_>
inline void BamlOutboundPanic::set_trace(int index, Arg_&& value, Args_... args) {
  ::google::protobuf::internal::AssignToString(*_internal_mutable_trace()->Mutable(index), ::std::forward<Arg_>(value),
                        args... );
}
template <typename Arg_, typename... Args_>
inline void BamlOutboundPanic::add_trace(Arg_&& value, Args_... args) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::google::protobuf::internal::AddToRepeatedPtrField(*_internal_mutable_trace(),
                               ::std::forward<Arg_>(value),
                               args... );
}
inline const ::google::protobuf::RepeatedPtrField<::std::string>& BamlOutboundPanic::trace()
    const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_trace();
}
inline ::google::protobuf::RepeatedPtrField<::std::string>* PROTOBUF_NONNULL
BamlOutboundPanic::mutable_trace() ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  return _internal_mutable_trace();
}
inline const ::google::protobuf::RepeatedPtrField<::std::string>&
BamlOutboundPanic::_internal_trace() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return _impl_.trace_;
}
inline ::google::protobuf::RepeatedPtrField<::std::string>* PROTOBUF_NONNULL
BamlOutboundPanic::_internal_mutable_trace() {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return &_impl_.trace_;
}

inline void BamlOutboundPanic::clear_is_exit_panic() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.is_exit_panic_ = false;
  _impl_._has_bits_[0] &= ~0x00000004u;
}
inline bool BamlOutboundPanic::is_exit_panic() const {
  return _internal_is_exit_panic();
}
inline void BamlOutboundPanic::set_is_exit_panic(bool value) {
  _internal_set_is_exit_panic(value);
  _impl_._has_bits_[0] |= 0x00000004u;
}
inline bool BamlOutboundPanic::_internal_is_exit_panic() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return _impl_.is_exit_panic_;
}
inline void BamlOutboundPanic::_internal_set_is_exit_panic(bool value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.is_exit_panic_ = value;
}

inline void BamlOutboundPanic::clear_exit_code() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.exit_code_ = ::int64_t{0};
  _impl_._has_bits_[0] &= ~0x00000002u;
}
inline ::int64_t BamlOutboundPanic::exit_code() const {
  return _internal_exit_code();
}
inline void BamlOutboundPanic::set_exit_code(::int64_t value) {
  _internal_set_exit_code(value);
  _impl_._has_bits_[0] |= 0x00000002u;
}
inline ::int64_t BamlOutboundPanic::_internal_exit_code() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return _impl_.exit_code_;
}
inline void BamlOutboundPanic::_internal_set_exit_code(::int64_t value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.exit_code_ = value;
}

inline bool BamlOutboundValue::has_null_value() const {
  return value_case() == kNullValue;
}
inline bool BamlOutboundValue::_internal_has_null_value() const {
  return value_case() == kNullValue;
}
inline void BamlOutboundValue::set_has_null_value() {
  _impl_._oneof_case_[0] = kNullValue;
}
inline void BamlOutboundValue::clear_null_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value_case() == kNullValue) {
    if (GetArena() == nullptr) {
      delete _impl_.value_.null_value_;
    } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
      if (_impl_.value_.null_value_ != nullptr) {
        _impl_.value_.null_value_->Clear();
      }
    }
    clear_has_value();
  }
}
inline ::baml_bridge::cffi::v1::BamlValueNull* PROTOBUF_NULLABLE BamlOutboundValue::release_null_value() {
  if (value_case() == kNullValue) {
    clear_has_value();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::BamlValueNull*>(_impl_.value_.null_value_);
    if (GetArena() != nullptr) {
      temp = ::google::protobuf::internal::DuplicateIfNonNull(temp);
    }
    _impl_.value_.null_value_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline const ::baml_bridge::cffi::v1::BamlValueNull& BamlOutboundValue::_internal_null_value() const {
  return value_case() == kNullValue ? *reinterpret_cast<::baml_bridge::cffi::v1::BamlValueNull*>(_impl_.value_.null_value_) : reinterpret_cast<::baml_bridge::cffi::v1::BamlValueNull&>(::baml_bridge::cffi::v1::_BamlValueNull_default_instance_);
}
inline const ::baml_bridge::cffi::v1::BamlValueNull& BamlOutboundValue::null_value() const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_null_value();
}
inline ::baml_bridge::cffi::v1::BamlValueNull* PROTOBUF_NULLABLE BamlOutboundValue::unsafe_arena_release_null_value() {
  if (value_case() == kNullValue) {
    clear_has_value();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::BamlValueNull*>(_impl_.value_.null_value_);
    _impl_.value_.null_value_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline void BamlOutboundValue::unsafe_arena_set_allocated_null_value(
    ::baml_bridge::cffi::v1::BamlValueNull* PROTOBUF_NULLABLE value) {
  clear_value();
  if (value) {
    set_has_null_value();
    _impl_.value_.null_value_ = reinterpret_cast<::google::protobuf::MessageLite*>(value);
  }
}
inline ::baml_bridge::cffi::v1::BamlValueNull* PROTOBUF_NONNULL BamlOutboundValue::_internal_mutable_null_value() {
  if (value_case() != kNullValue) {
    clear_value();
    set_has_null_value();
    _impl_.value_.null_value_ = reinterpret_cast<::google::protobuf::MessageLite*>(
        ::google::protobuf::MessageLite::DefaultConstruct<::baml_bridge::cffi::v1::BamlValueNull>(GetArena()));
  }
  return reinterpret_cast<::baml_bridge::cffi::v1::BamlValueNull*>(_impl_.value_.null_value_);
}
inline ::baml_bridge::cffi::v1::BamlValueNull* PROTOBUF_NONNULL BamlOutboundValue::mutable_null_value()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::baml_bridge::cffi::v1::BamlValueNull* _msg = _internal_mutable_null_value();
  return _msg;
}

inline bool BamlOutboundValue::has_string_value() const {
  return value_case() == kStringValue;
}
inline void BamlOutboundValue::set_has_string_value() {
  _impl_._oneof_case_[0] = kStringValue;
}
inline void BamlOutboundValue::clear_string_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value_case() == kStringValue) {
    _impl_.value_.string_value_.Destroy();
    clear_has_value();
  }
}
inline const ::std::string& BamlOutboundValue::string_value() const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_string_value();
}
template <typename Arg_, typename... Args_>
PROTOBUF_ALWAYS_INLINE void BamlOutboundValue::set_string_value(Arg_&& arg, Args_... args) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value_case() != kStringValue) {
    clear_value();

    set_has_string_value();
    _impl_.value_.string_value_.InitDefault();
  }
  _impl_.value_.string_value_.Set(static_cast<Arg_&&>(arg), args..., GetArena());
}
inline ::std::string* PROTOBUF_NONNULL BamlOutboundValue::mutable_string_value()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::std::string* _s = _internal_mutable_string_value();
  return _s;
}
inline const ::std::string& BamlOutboundValue::_internal_string_value() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  if (value_case() != kStringValue) {
    return ::google::protobuf::internal::GetEmptyStringAlreadyInited();
  }
  return _impl_.value_.string_value_.Get();
}
inline void BamlOutboundValue::_internal_set_string_value(const ::std::string& value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value_case() != kStringValue) {
    clear_value();

    set_has_string_value();
    _impl_.value_.string_value_.InitDefault();
  }
  _impl_.value_.string_value_.Set(value, GetArena());
}
inline ::std::string* PROTOBUF_NONNULL BamlOutboundValue::_internal_mutable_string_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value_case() != kStringValue) {
    clear_value();

    set_has_string_value();
    _impl_.value_.string_value_.InitDefault();
  }
  return _impl_.value_.string_value_.Mutable( GetArena());
}
inline ::std::string* PROTOBUF_NULLABLE BamlOutboundValue::release_string_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value_case() != kStringValue) {
    return nullptr;
  }
  clear_has_value();
  return _impl_.value_.string_value_.Release();
}
inline void BamlOutboundValue::set_allocated_string_value(::std::string* PROTOBUF_NULLABLE value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (has_value()) {
    clear_value();
  }
  if (value != nullptr) {
    set_has_string_value();
    _impl_.value_.string_value_.InitAllocated(value, GetArena());
  }
}

inline bool BamlOutboundValue::has_int_value() const {
  return value_case() == kIntValue;
}
inline void BamlOutboundValue::set_has_int_value() {
  _impl_._oneof_case_[0] = kIntValue;
}
inline void BamlOutboundValue::clear_int_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value_case() == kIntValue) {
    _impl_.value_.int_value_ = ::int64_t{0};
    clear_has_value();
  }
}
inline ::int64_t BamlOutboundValue::int_value() const {
  return _internal_int_value();
}
inline void BamlOutboundValue::set_int_value(::int64_t value) {
  if (value_case() != kIntValue) {
    clear_value();
    set_has_int_value();
  }
  _impl_.value_.int_value_ = value;
}
inline ::int64_t BamlOutboundValue::_internal_int_value() const {
  if (value_case() == kIntValue) {
    return _impl_.value_.int_value_;
  }
  return ::int64_t{0};
}

inline bool BamlOutboundValue::has_float_value() const {
  return value_case() == kFloatValue;
}
inline void BamlOutboundValue::set_has_float_value() {
  _impl_._oneof_case_[0] = kFloatValue;
}
inline void BamlOutboundValue::clear_float_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value_case() == kFloatValue) {
    _impl_.value_.float_value_ = 0;
    clear_has_value();
  }
}
inline double BamlOutboundValue::float_value() const {
  return _internal_float_value();
}
inline void BamlOutboundValue::set_float_value(double value) {
  if (value_case() != kFloatValue) {
    clear_value();
    set_has_float_value();
  }
  _impl_.value_.float_value_ = value;
}
inline double BamlOutboundValue::_internal_float_value() const {
  if (value_case() == kFloatValue) {
    return _impl_.value_.float_value_;
  }
  return 0;
}

inline bool BamlOutboundValue::has_bool_value() const {
  return value_case() == kBoolValue;
}
inline void BamlOutboundValue::set_has_bool_value() {
  _impl_._oneof_case_[0] = kBoolValue;
}
inline void BamlOutboundValue::clear_bool_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value_case() == kBoolValue) {
    _impl_.value_.bool_value_ = false;
    clear_has_value();
  }
}
inline bool BamlOutboundValue::bool_value() const {
  return _internal_bool_value();
}
inline void BamlOutboundValue::set_bool_value(bool value) {
  if (value_case() != kBoolValue) {
    clear_value();
    set_has_bool_value();
  }
  _impl_.value_.bool_value_ = value;
}
inline bool BamlOutboundValue::_internal_bool_value() const {
  if (value_case() == kBoolValue) {
    return _impl_.value_.bool_value_;
  }
  return false;
}

inline bool BamlOutboundValue::has_class_value() const {
  return value_case() == kClassValue;
}
inline bool BamlOutboundValue::_internal_has_class_value() const {
  return value_case() == kClassValue;
}
inline void BamlOutboundValue::set_has_class_value() {
  _impl_._oneof_case_[0] = kClassValue;
}
inline void BamlOutboundValue::clear_class_value() {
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
inline ::baml_bridge::cffi::v1::BamlValueClass* PROTOBUF_NULLABLE BamlOutboundValue::release_class_value() {
  if (value_case() == kClassValue) {
    clear_has_value();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::BamlValueClass*>(_impl_.value_.class_value_);
    if (GetArena() != nullptr) {
      temp = ::google::protobuf::internal::DuplicateIfNonNull(temp);
    }
    _impl_.value_.class_value_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline const ::baml_bridge::cffi::v1::BamlValueClass& BamlOutboundValue::_internal_class_value() const {
  return value_case() == kClassValue ? *reinterpret_cast<::baml_bridge::cffi::v1::BamlValueClass*>(_impl_.value_.class_value_) : reinterpret_cast<::baml_bridge::cffi::v1::BamlValueClass&>(::baml_bridge::cffi::v1::_BamlValueClass_default_instance_);
}
inline const ::baml_bridge::cffi::v1::BamlValueClass& BamlOutboundValue::class_value() const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_class_value();
}
inline ::baml_bridge::cffi::v1::BamlValueClass* PROTOBUF_NULLABLE BamlOutboundValue::unsafe_arena_release_class_value() {
  if (value_case() == kClassValue) {
    clear_has_value();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::BamlValueClass*>(_impl_.value_.class_value_);
    _impl_.value_.class_value_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline void BamlOutboundValue::unsafe_arena_set_allocated_class_value(
    ::baml_bridge::cffi::v1::BamlValueClass* PROTOBUF_NULLABLE value) {
  clear_value();
  if (value) {
    set_has_class_value();
    _impl_.value_.class_value_ = reinterpret_cast<::google::protobuf::MessageLite*>(value);
  }
}
inline ::baml_bridge::cffi::v1::BamlValueClass* PROTOBUF_NONNULL BamlOutboundValue::_internal_mutable_class_value() {
  if (value_case() != kClassValue) {
    clear_value();
    set_has_class_value();
    _impl_.value_.class_value_ = reinterpret_cast<::google::protobuf::MessageLite*>(
        ::google::protobuf::MessageLite::DefaultConstruct<::baml_bridge::cffi::v1::BamlValueClass>(GetArena()));
  }
  return reinterpret_cast<::baml_bridge::cffi::v1::BamlValueClass*>(_impl_.value_.class_value_);
}
inline ::baml_bridge::cffi::v1::BamlValueClass* PROTOBUF_NONNULL BamlOutboundValue::mutable_class_value()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::baml_bridge::cffi::v1::BamlValueClass* _msg = _internal_mutable_class_value();
  return _msg;
}

inline bool BamlOutboundValue::has_enum_value() const {
  return value_case() == kEnumValue;
}
inline bool BamlOutboundValue::_internal_has_enum_value() const {
  return value_case() == kEnumValue;
}
inline void BamlOutboundValue::set_has_enum_value() {
  _impl_._oneof_case_[0] = kEnumValue;
}
inline void BamlOutboundValue::clear_enum_value() {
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
inline ::baml_bridge::cffi::v1::BamlValueEnum* PROTOBUF_NULLABLE BamlOutboundValue::release_enum_value() {
  if (value_case() == kEnumValue) {
    clear_has_value();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::BamlValueEnum*>(_impl_.value_.enum_value_);
    if (GetArena() != nullptr) {
      temp = ::google::protobuf::internal::DuplicateIfNonNull(temp);
    }
    _impl_.value_.enum_value_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline const ::baml_bridge::cffi::v1::BamlValueEnum& BamlOutboundValue::_internal_enum_value() const {
  return value_case() == kEnumValue ? *reinterpret_cast<::baml_bridge::cffi::v1::BamlValueEnum*>(_impl_.value_.enum_value_) : reinterpret_cast<::baml_bridge::cffi::v1::BamlValueEnum&>(::baml_bridge::cffi::v1::_BamlValueEnum_default_instance_);
}
inline const ::baml_bridge::cffi::v1::BamlValueEnum& BamlOutboundValue::enum_value() const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_enum_value();
}
inline ::baml_bridge::cffi::v1::BamlValueEnum* PROTOBUF_NULLABLE BamlOutboundValue::unsafe_arena_release_enum_value() {
  if (value_case() == kEnumValue) {
    clear_has_value();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::BamlValueEnum*>(_impl_.value_.enum_value_);
    _impl_.value_.enum_value_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline void BamlOutboundValue::unsafe_arena_set_allocated_enum_value(
    ::baml_bridge::cffi::v1::BamlValueEnum* PROTOBUF_NULLABLE value) {
  clear_value();
  if (value) {
    set_has_enum_value();
    _impl_.value_.enum_value_ = reinterpret_cast<::google::protobuf::MessageLite*>(value);
  }
}
inline ::baml_bridge::cffi::v1::BamlValueEnum* PROTOBUF_NONNULL BamlOutboundValue::_internal_mutable_enum_value() {
  if (value_case() != kEnumValue) {
    clear_value();
    set_has_enum_value();
    _impl_.value_.enum_value_ = reinterpret_cast<::google::protobuf::MessageLite*>(
        ::google::protobuf::MessageLite::DefaultConstruct<::baml_bridge::cffi::v1::BamlValueEnum>(GetArena()));
  }
  return reinterpret_cast<::baml_bridge::cffi::v1::BamlValueEnum*>(_impl_.value_.enum_value_);
}
inline ::baml_bridge::cffi::v1::BamlValueEnum* PROTOBUF_NONNULL BamlOutboundValue::mutable_enum_value()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::baml_bridge::cffi::v1::BamlValueEnum* _msg = _internal_mutable_enum_value();
  return _msg;
}

inline bool BamlOutboundValue::has_literal_value() const {
  return value_case() == kLiteralValue;
}
inline bool BamlOutboundValue::_internal_has_literal_value() const {
  return value_case() == kLiteralValue;
}
inline void BamlOutboundValue::set_has_literal_value() {
  _impl_._oneof_case_[0] = kLiteralValue;
}
inline void BamlOutboundValue::clear_literal_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value_case() == kLiteralValue) {
    if (GetArena() == nullptr) {
      delete _impl_.value_.literal_value_;
    } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
      if (_impl_.value_.literal_value_ != nullptr) {
        _impl_.value_.literal_value_->Clear();
      }
    }
    clear_has_value();
  }
}
inline ::baml_bridge::cffi::v1::BamlLiteralValue* PROTOBUF_NULLABLE BamlOutboundValue::release_literal_value() {
  if (value_case() == kLiteralValue) {
    clear_has_value();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::BamlLiteralValue*>(_impl_.value_.literal_value_);
    if (GetArena() != nullptr) {
      temp = ::google::protobuf::internal::DuplicateIfNonNull(temp);
    }
    _impl_.value_.literal_value_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline const ::baml_bridge::cffi::v1::BamlLiteralValue& BamlOutboundValue::_internal_literal_value() const {
  return value_case() == kLiteralValue ? *reinterpret_cast<::baml_bridge::cffi::v1::BamlLiteralValue*>(_impl_.value_.literal_value_) : reinterpret_cast<::baml_bridge::cffi::v1::BamlLiteralValue&>(::baml_bridge::cffi::v1::_BamlLiteralValue_default_instance_);
}
inline const ::baml_bridge::cffi::v1::BamlLiteralValue& BamlOutboundValue::literal_value() const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_literal_value();
}
inline ::baml_bridge::cffi::v1::BamlLiteralValue* PROTOBUF_NULLABLE BamlOutboundValue::unsafe_arena_release_literal_value() {
  if (value_case() == kLiteralValue) {
    clear_has_value();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::BamlLiteralValue*>(_impl_.value_.literal_value_);
    _impl_.value_.literal_value_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline void BamlOutboundValue::unsafe_arena_set_allocated_literal_value(
    ::baml_bridge::cffi::v1::BamlLiteralValue* PROTOBUF_NULLABLE value) {
  clear_value();
  if (value) {
    set_has_literal_value();
    _impl_.value_.literal_value_ = reinterpret_cast<::google::protobuf::MessageLite*>(value);
  }
}
inline ::baml_bridge::cffi::v1::BamlLiteralValue* PROTOBUF_NONNULL BamlOutboundValue::_internal_mutable_literal_value() {
  if (value_case() != kLiteralValue) {
    clear_value();
    set_has_literal_value();
    _impl_.value_.literal_value_ = reinterpret_cast<::google::protobuf::MessageLite*>(
        ::google::protobuf::MessageLite::DefaultConstruct<::baml_bridge::cffi::v1::BamlLiteralValue>(GetArena()));
  }
  return reinterpret_cast<::baml_bridge::cffi::v1::BamlLiteralValue*>(_impl_.value_.literal_value_);
}
inline ::baml_bridge::cffi::v1::BamlLiteralValue* PROTOBUF_NONNULL BamlOutboundValue::mutable_literal_value()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::baml_bridge::cffi::v1::BamlLiteralValue* _msg = _internal_mutable_literal_value();
  return _msg;
}

inline bool BamlOutboundValue::has_list_value() const {
  return value_case() == kListValue;
}
inline bool BamlOutboundValue::_internal_has_list_value() const {
  return value_case() == kListValue;
}
inline void BamlOutboundValue::set_has_list_value() {
  _impl_._oneof_case_[0] = kListValue;
}
inline void BamlOutboundValue::clear_list_value() {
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
inline ::baml_bridge::cffi::v1::BamlValueList* PROTOBUF_NULLABLE BamlOutboundValue::release_list_value() {
  if (value_case() == kListValue) {
    clear_has_value();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::BamlValueList*>(_impl_.value_.list_value_);
    if (GetArena() != nullptr) {
      temp = ::google::protobuf::internal::DuplicateIfNonNull(temp);
    }
    _impl_.value_.list_value_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline const ::baml_bridge::cffi::v1::BamlValueList& BamlOutboundValue::_internal_list_value() const {
  return value_case() == kListValue ? *reinterpret_cast<::baml_bridge::cffi::v1::BamlValueList*>(_impl_.value_.list_value_) : reinterpret_cast<::baml_bridge::cffi::v1::BamlValueList&>(::baml_bridge::cffi::v1::_BamlValueList_default_instance_);
}
inline const ::baml_bridge::cffi::v1::BamlValueList& BamlOutboundValue::list_value() const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_list_value();
}
inline ::baml_bridge::cffi::v1::BamlValueList* PROTOBUF_NULLABLE BamlOutboundValue::unsafe_arena_release_list_value() {
  if (value_case() == kListValue) {
    clear_has_value();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::BamlValueList*>(_impl_.value_.list_value_);
    _impl_.value_.list_value_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline void BamlOutboundValue::unsafe_arena_set_allocated_list_value(
    ::baml_bridge::cffi::v1::BamlValueList* PROTOBUF_NULLABLE value) {
  clear_value();
  if (value) {
    set_has_list_value();
    _impl_.value_.list_value_ = reinterpret_cast<::google::protobuf::MessageLite*>(value);
  }
}
inline ::baml_bridge::cffi::v1::BamlValueList* PROTOBUF_NONNULL BamlOutboundValue::_internal_mutable_list_value() {
  if (value_case() != kListValue) {
    clear_value();
    set_has_list_value();
    _impl_.value_.list_value_ = reinterpret_cast<::google::protobuf::MessageLite*>(
        ::google::protobuf::MessageLite::DefaultConstruct<::baml_bridge::cffi::v1::BamlValueList>(GetArena()));
  }
  return reinterpret_cast<::baml_bridge::cffi::v1::BamlValueList*>(_impl_.value_.list_value_);
}
inline ::baml_bridge::cffi::v1::BamlValueList* PROTOBUF_NONNULL BamlOutboundValue::mutable_list_value()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::baml_bridge::cffi::v1::BamlValueList* _msg = _internal_mutable_list_value();
  return _msg;
}

inline bool BamlOutboundValue::has_map_value() const {
  return value_case() == kMapValue;
}
inline bool BamlOutboundValue::_internal_has_map_value() const {
  return value_case() == kMapValue;
}
inline void BamlOutboundValue::set_has_map_value() {
  _impl_._oneof_case_[0] = kMapValue;
}
inline void BamlOutboundValue::clear_map_value() {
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
inline ::baml_bridge::cffi::v1::BamlValueMap* PROTOBUF_NULLABLE BamlOutboundValue::release_map_value() {
  if (value_case() == kMapValue) {
    clear_has_value();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::BamlValueMap*>(_impl_.value_.map_value_);
    if (GetArena() != nullptr) {
      temp = ::google::protobuf::internal::DuplicateIfNonNull(temp);
    }
    _impl_.value_.map_value_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline const ::baml_bridge::cffi::v1::BamlValueMap& BamlOutboundValue::_internal_map_value() const {
  return value_case() == kMapValue ? *reinterpret_cast<::baml_bridge::cffi::v1::BamlValueMap*>(_impl_.value_.map_value_) : reinterpret_cast<::baml_bridge::cffi::v1::BamlValueMap&>(::baml_bridge::cffi::v1::_BamlValueMap_default_instance_);
}
inline const ::baml_bridge::cffi::v1::BamlValueMap& BamlOutboundValue::map_value() const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_map_value();
}
inline ::baml_bridge::cffi::v1::BamlValueMap* PROTOBUF_NULLABLE BamlOutboundValue::unsafe_arena_release_map_value() {
  if (value_case() == kMapValue) {
    clear_has_value();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::BamlValueMap*>(_impl_.value_.map_value_);
    _impl_.value_.map_value_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline void BamlOutboundValue::unsafe_arena_set_allocated_map_value(
    ::baml_bridge::cffi::v1::BamlValueMap* PROTOBUF_NULLABLE value) {
  clear_value();
  if (value) {
    set_has_map_value();
    _impl_.value_.map_value_ = reinterpret_cast<::google::protobuf::MessageLite*>(value);
  }
}
inline ::baml_bridge::cffi::v1::BamlValueMap* PROTOBUF_NONNULL BamlOutboundValue::_internal_mutable_map_value() {
  if (value_case() != kMapValue) {
    clear_value();
    set_has_map_value();
    _impl_.value_.map_value_ = reinterpret_cast<::google::protobuf::MessageLite*>(
        ::google::protobuf::MessageLite::DefaultConstruct<::baml_bridge::cffi::v1::BamlValueMap>(GetArena()));
  }
  return reinterpret_cast<::baml_bridge::cffi::v1::BamlValueMap*>(_impl_.value_.map_value_);
}
inline ::baml_bridge::cffi::v1::BamlValueMap* PROTOBUF_NONNULL BamlOutboundValue::mutable_map_value()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::baml_bridge::cffi::v1::BamlValueMap* _msg = _internal_mutable_map_value();
  return _msg;
}

inline bool BamlOutboundValue::has_union_variant_value() const {
  return value_case() == kUnionVariantValue;
}
inline bool BamlOutboundValue::_internal_has_union_variant_value() const {
  return value_case() == kUnionVariantValue;
}
inline void BamlOutboundValue::set_has_union_variant_value() {
  _impl_._oneof_case_[0] = kUnionVariantValue;
}
inline void BamlOutboundValue::clear_union_variant_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value_case() == kUnionVariantValue) {
    if (GetArena() == nullptr) {
      delete _impl_.value_.union_variant_value_;
    } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
      if (_impl_.value_.union_variant_value_ != nullptr) {
        _impl_.value_.union_variant_value_->Clear();
      }
    }
    clear_has_value();
  }
}
inline ::baml_bridge::cffi::v1::BamlValueUnionVariant* PROTOBUF_NULLABLE BamlOutboundValue::release_union_variant_value() {
  if (value_case() == kUnionVariantValue) {
    clear_has_value();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::BamlValueUnionVariant*>(_impl_.value_.union_variant_value_);
    if (GetArena() != nullptr) {
      temp = ::google::protobuf::internal::DuplicateIfNonNull(temp);
    }
    _impl_.value_.union_variant_value_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline const ::baml_bridge::cffi::v1::BamlValueUnionVariant& BamlOutboundValue::_internal_union_variant_value() const {
  return value_case() == kUnionVariantValue ? *reinterpret_cast<::baml_bridge::cffi::v1::BamlValueUnionVariant*>(_impl_.value_.union_variant_value_) : reinterpret_cast<::baml_bridge::cffi::v1::BamlValueUnionVariant&>(::baml_bridge::cffi::v1::_BamlValueUnionVariant_default_instance_);
}
inline const ::baml_bridge::cffi::v1::BamlValueUnionVariant& BamlOutboundValue::union_variant_value() const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_union_variant_value();
}
inline ::baml_bridge::cffi::v1::BamlValueUnionVariant* PROTOBUF_NULLABLE BamlOutboundValue::unsafe_arena_release_union_variant_value() {
  if (value_case() == kUnionVariantValue) {
    clear_has_value();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::BamlValueUnionVariant*>(_impl_.value_.union_variant_value_);
    _impl_.value_.union_variant_value_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline void BamlOutboundValue::unsafe_arena_set_allocated_union_variant_value(
    ::baml_bridge::cffi::v1::BamlValueUnionVariant* PROTOBUF_NULLABLE value) {
  clear_value();
  if (value) {
    set_has_union_variant_value();
    _impl_.value_.union_variant_value_ = reinterpret_cast<::google::protobuf::MessageLite*>(value);
  }
}
inline ::baml_bridge::cffi::v1::BamlValueUnionVariant* PROTOBUF_NONNULL BamlOutboundValue::_internal_mutable_union_variant_value() {
  if (value_case() != kUnionVariantValue) {
    clear_value();
    set_has_union_variant_value();
    _impl_.value_.union_variant_value_ = reinterpret_cast<::google::protobuf::MessageLite*>(
        ::google::protobuf::MessageLite::DefaultConstruct<::baml_bridge::cffi::v1::BamlValueUnionVariant>(GetArena()));
  }
  return reinterpret_cast<::baml_bridge::cffi::v1::BamlValueUnionVariant*>(_impl_.value_.union_variant_value_);
}
inline ::baml_bridge::cffi::v1::BamlValueUnionVariant* PROTOBUF_NONNULL BamlOutboundValue::mutable_union_variant_value()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::baml_bridge::cffi::v1::BamlValueUnionVariant* _msg = _internal_mutable_union_variant_value();
  return _msg;
}

inline bool BamlOutboundValue::has_handle_value() const {
  return value_case() == kHandleValue;
}
inline bool BamlOutboundValue::_internal_has_handle_value() const {
  return value_case() == kHandleValue;
}
inline void BamlOutboundValue::set_has_handle_value() {
  _impl_._oneof_case_[0] = kHandleValue;
}
inline void BamlOutboundValue::clear_handle_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value_case() == kHandleValue) {
    if (GetArena() == nullptr) {
      delete _impl_.value_.handle_value_;
    } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
      if (_impl_.value_.handle_value_ != nullptr) {
        _impl_.value_.handle_value_->Clear();
      }
    }
    clear_has_value();
  }
}
inline ::baml_bridge::cffi::v1::BamlOutboundHandle* PROTOBUF_NULLABLE BamlOutboundValue::release_handle_value() {
  if (value_case() == kHandleValue) {
    clear_has_value();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::BamlOutboundHandle*>(_impl_.value_.handle_value_);
    if (GetArena() != nullptr) {
      temp = ::google::protobuf::internal::DuplicateIfNonNull(temp);
    }
    _impl_.value_.handle_value_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline const ::baml_bridge::cffi::v1::BamlOutboundHandle& BamlOutboundValue::_internal_handle_value() const {
  return value_case() == kHandleValue ? *reinterpret_cast<::baml_bridge::cffi::v1::BamlOutboundHandle*>(_impl_.value_.handle_value_) : reinterpret_cast<::baml_bridge::cffi::v1::BamlOutboundHandle&>(::baml_bridge::cffi::v1::_BamlOutboundHandle_default_instance_);
}
inline const ::baml_bridge::cffi::v1::BamlOutboundHandle& BamlOutboundValue::handle_value() const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_handle_value();
}
inline ::baml_bridge::cffi::v1::BamlOutboundHandle* PROTOBUF_NULLABLE BamlOutboundValue::unsafe_arena_release_handle_value() {
  if (value_case() == kHandleValue) {
    clear_has_value();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::BamlOutboundHandle*>(_impl_.value_.handle_value_);
    _impl_.value_.handle_value_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline void BamlOutboundValue::unsafe_arena_set_allocated_handle_value(
    ::baml_bridge::cffi::v1::BamlOutboundHandle* PROTOBUF_NULLABLE value) {
  clear_value();
  if (value) {
    set_has_handle_value();
    _impl_.value_.handle_value_ = reinterpret_cast<::google::protobuf::MessageLite*>(value);
  }
}
inline ::baml_bridge::cffi::v1::BamlOutboundHandle* PROTOBUF_NONNULL BamlOutboundValue::_internal_mutable_handle_value() {
  if (value_case() != kHandleValue) {
    clear_value();
    set_has_handle_value();
    _impl_.value_.handle_value_ = reinterpret_cast<::google::protobuf::MessageLite*>(
        ::google::protobuf::MessageLite::DefaultConstruct<::baml_bridge::cffi::v1::BamlOutboundHandle>(GetArena()));
  }
  return reinterpret_cast<::baml_bridge::cffi::v1::BamlOutboundHandle*>(_impl_.value_.handle_value_);
}
inline ::baml_bridge::cffi::v1::BamlOutboundHandle* PROTOBUF_NONNULL BamlOutboundValue::mutable_handle_value()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::baml_bridge::cffi::v1::BamlOutboundHandle* _msg = _internal_mutable_handle_value();
  return _msg;
}

inline bool BamlOutboundValue::has_media_value() const {
  return value_case() == kMediaValue;
}
inline bool BamlOutboundValue::_internal_has_media_value() const {
  return value_case() == kMediaValue;
}
inline void BamlOutboundValue::set_has_media_value() {
  _impl_._oneof_case_[0] = kMediaValue;
}
inline void BamlOutboundValue::clear_media_value() {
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
inline ::baml_bridge::cffi::v1::BamlValueMedia* PROTOBUF_NULLABLE BamlOutboundValue::release_media_value() {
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
inline const ::baml_bridge::cffi::v1::BamlValueMedia& BamlOutboundValue::_internal_media_value() const {
  return value_case() == kMediaValue ? *reinterpret_cast<::baml_bridge::cffi::v1::BamlValueMedia*>(_impl_.value_.media_value_) : reinterpret_cast<::baml_bridge::cffi::v1::BamlValueMedia&>(::baml_bridge::cffi::v1::_BamlValueMedia_default_instance_);
}
inline const ::baml_bridge::cffi::v1::BamlValueMedia& BamlOutboundValue::media_value() const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_media_value();
}
inline ::baml_bridge::cffi::v1::BamlValueMedia* PROTOBUF_NULLABLE BamlOutboundValue::unsafe_arena_release_media_value() {
  if (value_case() == kMediaValue) {
    clear_has_value();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::BamlValueMedia*>(_impl_.value_.media_value_);
    _impl_.value_.media_value_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline void BamlOutboundValue::unsafe_arena_set_allocated_media_value(
    ::baml_bridge::cffi::v1::BamlValueMedia* PROTOBUF_NULLABLE value) {
  clear_value();
  if (value) {
    set_has_media_value();
    _impl_.value_.media_value_ = reinterpret_cast<::google::protobuf::MessageLite*>(value);
  }
}
inline ::baml_bridge::cffi::v1::BamlValueMedia* PROTOBUF_NONNULL BamlOutboundValue::_internal_mutable_media_value() {
  if (value_case() != kMediaValue) {
    clear_value();
    set_has_media_value();
    _impl_.value_.media_value_ = reinterpret_cast<::google::protobuf::MessageLite*>(
        ::google::protobuf::MessageLite::DefaultConstruct<::baml_bridge::cffi::v1::BamlValueMedia>(GetArena()));
  }
  return reinterpret_cast<::baml_bridge::cffi::v1::BamlValueMedia*>(_impl_.value_.media_value_);
}
inline ::baml_bridge::cffi::v1::BamlValueMedia* PROTOBUF_NONNULL BamlOutboundValue::mutable_media_value()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::baml_bridge::cffi::v1::BamlValueMedia* _msg = _internal_mutable_media_value();
  return _msg;
}

inline bool BamlOutboundValue::has_prompt_ast_value() const {
  return value_case() == kPromptAstValue;
}
inline bool BamlOutboundValue::_internal_has_prompt_ast_value() const {
  return value_case() == kPromptAstValue;
}
inline void BamlOutboundValue::set_has_prompt_ast_value() {
  _impl_._oneof_case_[0] = kPromptAstValue;
}
inline void BamlOutboundValue::clear_prompt_ast_value() {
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
inline ::baml_bridge::cffi::v1::BamlValuePromptAst* PROTOBUF_NULLABLE BamlOutboundValue::release_prompt_ast_value() {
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
inline const ::baml_bridge::cffi::v1::BamlValuePromptAst& BamlOutboundValue::_internal_prompt_ast_value() const {
  return value_case() == kPromptAstValue ? *reinterpret_cast<::baml_bridge::cffi::v1::BamlValuePromptAst*>(_impl_.value_.prompt_ast_value_) : reinterpret_cast<::baml_bridge::cffi::v1::BamlValuePromptAst&>(::baml_bridge::cffi::v1::_BamlValuePromptAst_default_instance_);
}
inline const ::baml_bridge::cffi::v1::BamlValuePromptAst& BamlOutboundValue::prompt_ast_value() const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_prompt_ast_value();
}
inline ::baml_bridge::cffi::v1::BamlValuePromptAst* PROTOBUF_NULLABLE BamlOutboundValue::unsafe_arena_release_prompt_ast_value() {
  if (value_case() == kPromptAstValue) {
    clear_has_value();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::BamlValuePromptAst*>(_impl_.value_.prompt_ast_value_);
    _impl_.value_.prompt_ast_value_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline void BamlOutboundValue::unsafe_arena_set_allocated_prompt_ast_value(
    ::baml_bridge::cffi::v1::BamlValuePromptAst* PROTOBUF_NULLABLE value) {
  clear_value();
  if (value) {
    set_has_prompt_ast_value();
    _impl_.value_.prompt_ast_value_ = reinterpret_cast<::google::protobuf::MessageLite*>(value);
  }
}
inline ::baml_bridge::cffi::v1::BamlValuePromptAst* PROTOBUF_NONNULL BamlOutboundValue::_internal_mutable_prompt_ast_value() {
  if (value_case() != kPromptAstValue) {
    clear_value();
    set_has_prompt_ast_value();
    _impl_.value_.prompt_ast_value_ = reinterpret_cast<::google::protobuf::MessageLite*>(
        ::google::protobuf::MessageLite::DefaultConstruct<::baml_bridge::cffi::v1::BamlValuePromptAst>(GetArena()));
  }
  return reinterpret_cast<::baml_bridge::cffi::v1::BamlValuePromptAst*>(_impl_.value_.prompt_ast_value_);
}
inline ::baml_bridge::cffi::v1::BamlValuePromptAst* PROTOBUF_NONNULL BamlOutboundValue::mutable_prompt_ast_value()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::baml_bridge::cffi::v1::BamlValuePromptAst* _msg = _internal_mutable_prompt_ast_value();
  return _msg;
}

inline bool BamlOutboundValue::has_uint8array_value() const {
  return value_case() == kUint8ArrayValue;
}
inline void BamlOutboundValue::set_has_uint8array_value() {
  _impl_._oneof_case_[0] = kUint8ArrayValue;
}
inline void BamlOutboundValue::clear_uint8array_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value_case() == kUint8ArrayValue) {
    _impl_.value_.uint8array_value_.Destroy();
    clear_has_value();
  }
}
inline const ::std::string& BamlOutboundValue::uint8array_value() const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_uint8array_value();
}
template <typename Arg_, typename... Args_>
PROTOBUF_ALWAYS_INLINE void BamlOutboundValue::set_uint8array_value(Arg_&& arg, Args_... args) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value_case() != kUint8ArrayValue) {
    clear_value();

    set_has_uint8array_value();
    _impl_.value_.uint8array_value_.InitDefault();
  }
  _impl_.value_.uint8array_value_.SetBytes(static_cast<Arg_&&>(arg), args..., GetArena());
}
inline ::std::string* PROTOBUF_NONNULL BamlOutboundValue::mutable_uint8array_value()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::std::string* _s = _internal_mutable_uint8array_value();
  return _s;
}
inline const ::std::string& BamlOutboundValue::_internal_uint8array_value() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  if (value_case() != kUint8ArrayValue) {
    return ::google::protobuf::internal::GetEmptyStringAlreadyInited();
  }
  return _impl_.value_.uint8array_value_.Get();
}
inline void BamlOutboundValue::_internal_set_uint8array_value(const ::std::string& value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value_case() != kUint8ArrayValue) {
    clear_value();

    set_has_uint8array_value();
    _impl_.value_.uint8array_value_.InitDefault();
  }
  _impl_.value_.uint8array_value_.Set(value, GetArena());
}
inline ::std::string* PROTOBUF_NONNULL BamlOutboundValue::_internal_mutable_uint8array_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value_case() != kUint8ArrayValue) {
    clear_value();

    set_has_uint8array_value();
    _impl_.value_.uint8array_value_.InitDefault();
  }
  return _impl_.value_.uint8array_value_.Mutable( GetArena());
}
inline ::std::string* PROTOBUF_NULLABLE BamlOutboundValue::release_uint8array_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value_case() != kUint8ArrayValue) {
    return nullptr;
  }
  clear_has_value();
  return _impl_.value_.uint8array_value_.Release();
}
inline void BamlOutboundValue::set_allocated_uint8array_value(::std::string* PROTOBUF_NULLABLE value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (has_value()) {
    clear_value();
  }
  if (value != nullptr) {
    set_has_uint8array_value();
    _impl_.value_.uint8array_value_.InitAllocated(value, GetArena());
  }
}

inline bool BamlOutboundValue::has_bigint_value() const {
  return value_case() == kBigintValue;
}
inline void BamlOutboundValue::set_has_bigint_value() {
  _impl_._oneof_case_[0] = kBigintValue;
}
inline void BamlOutboundValue::clear_bigint_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value_case() == kBigintValue) {
    _impl_.value_.bigint_value_.Destroy();
    clear_has_value();
  }
}
inline const ::std::string& BamlOutboundValue::bigint_value() const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_bigint_value();
}
template <typename Arg_, typename... Args_>
PROTOBUF_ALWAYS_INLINE void BamlOutboundValue::set_bigint_value(Arg_&& arg, Args_... args) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value_case() != kBigintValue) {
    clear_value();

    set_has_bigint_value();
    _impl_.value_.bigint_value_.InitDefault();
  }
  _impl_.value_.bigint_value_.Set(static_cast<Arg_&&>(arg), args..., GetArena());
}
inline ::std::string* PROTOBUF_NONNULL BamlOutboundValue::mutable_bigint_value()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::std::string* _s = _internal_mutable_bigint_value();
  return _s;
}
inline const ::std::string& BamlOutboundValue::_internal_bigint_value() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  if (value_case() != kBigintValue) {
    return ::google::protobuf::internal::GetEmptyStringAlreadyInited();
  }
  return _impl_.value_.bigint_value_.Get();
}
inline void BamlOutboundValue::_internal_set_bigint_value(const ::std::string& value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value_case() != kBigintValue) {
    clear_value();

    set_has_bigint_value();
    _impl_.value_.bigint_value_.InitDefault();
  }
  _impl_.value_.bigint_value_.Set(value, GetArena());
}
inline ::std::string* PROTOBUF_NONNULL BamlOutboundValue::_internal_mutable_bigint_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value_case() != kBigintValue) {
    clear_value();

    set_has_bigint_value();
    _impl_.value_.bigint_value_.InitDefault();
  }
  return _impl_.value_.bigint_value_.Mutable( GetArena());
}
inline ::std::string* PROTOBUF_NULLABLE BamlOutboundValue::release_bigint_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value_case() != kBigintValue) {
    return nullptr;
  }
  clear_has_value();
  return _impl_.value_.bigint_value_.Release();
}
inline void BamlOutboundValue::set_allocated_bigint_value(::std::string* PROTOBUF_NULLABLE value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (has_value()) {
    clear_value();
  }
  if (value != nullptr) {
    set_has_bigint_value();
    _impl_.value_.bigint_value_.InitAllocated(value, GetArena());
  }
}

inline bool BamlOutboundValue::has_ty_value() const {
  return value_case() == kTyValue;
}
inline bool BamlOutboundValue::_internal_has_ty_value() const {
  return value_case() == kTyValue;
}
inline void BamlOutboundValue::set_has_ty_value() {
  _impl_._oneof_case_[0] = kTyValue;
}
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE BamlOutboundValue::release_ty_value() {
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
inline const ::baml_bridge::cffi::v1::BamlTy& BamlOutboundValue::_internal_ty_value() const {
  return value_case() == kTyValue ? *reinterpret_cast<::baml_bridge::cffi::v1::BamlTy*>(_impl_.value_.ty_value_) : reinterpret_cast<::baml_bridge::cffi::v1::BamlTy&>(::baml_bridge::cffi::v1::_BamlTy_default_instance_);
}
inline const ::baml_bridge::cffi::v1::BamlTy& BamlOutboundValue::ty_value() const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_ty_value();
}
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE BamlOutboundValue::unsafe_arena_release_ty_value() {
  if (value_case() == kTyValue) {
    clear_has_value();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::BamlTy*>(_impl_.value_.ty_value_);
    _impl_.value_.ty_value_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline void BamlOutboundValue::unsafe_arena_set_allocated_ty_value(
    ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE value) {
  clear_value();
  if (value) {
    set_has_ty_value();
    _impl_.value_.ty_value_ = reinterpret_cast<::google::protobuf::MessageLite*>(value);
  }
}
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL BamlOutboundValue::_internal_mutable_ty_value() {
  if (value_case() != kTyValue) {
    clear_value();
    set_has_ty_value();
    _impl_.value_.ty_value_ = reinterpret_cast<::google::protobuf::MessageLite*>(
        ::google::protobuf::MessageLite::DefaultConstruct<::baml_bridge::cffi::v1::BamlTy>(GetArena()));
  }
  return reinterpret_cast<::baml_bridge::cffi::v1::BamlTy*>(_impl_.value_.ty_value_);
}
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL BamlOutboundValue::mutable_ty_value()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::baml_bridge::cffi::v1::BamlTy* _msg = _internal_mutable_ty_value();
  return _msg;
}

inline bool BamlOutboundValue::has_tuple_value() const {
  return value_case() == kTupleValue;
}
inline bool BamlOutboundValue::_internal_has_tuple_value() const {
  return value_case() == kTupleValue;
}
inline void BamlOutboundValue::set_has_tuple_value() {
  _impl_._oneof_case_[0] = kTupleValue;
}
inline void BamlOutboundValue::clear_tuple_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value_case() == kTupleValue) {
    if (GetArena() == nullptr) {
      delete _impl_.value_.tuple_value_;
    } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
      if (_impl_.value_.tuple_value_ != nullptr) {
        _impl_.value_.tuple_value_->Clear();
      }
    }
    clear_has_value();
  }
}
inline ::baml_bridge::cffi::v1::BamlValueTuple* PROTOBUF_NULLABLE BamlOutboundValue::release_tuple_value() {
  if (value_case() == kTupleValue) {
    clear_has_value();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::BamlValueTuple*>(_impl_.value_.tuple_value_);
    if (GetArena() != nullptr) {
      temp = ::google::protobuf::internal::DuplicateIfNonNull(temp);
    }
    _impl_.value_.tuple_value_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline const ::baml_bridge::cffi::v1::BamlValueTuple& BamlOutboundValue::_internal_tuple_value() const {
  return value_case() == kTupleValue ? *reinterpret_cast<::baml_bridge::cffi::v1::BamlValueTuple*>(_impl_.value_.tuple_value_) : reinterpret_cast<::baml_bridge::cffi::v1::BamlValueTuple&>(::baml_bridge::cffi::v1::_BamlValueTuple_default_instance_);
}
inline const ::baml_bridge::cffi::v1::BamlValueTuple& BamlOutboundValue::tuple_value() const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_tuple_value();
}
inline ::baml_bridge::cffi::v1::BamlValueTuple* PROTOBUF_NULLABLE BamlOutboundValue::unsafe_arena_release_tuple_value() {
  if (value_case() == kTupleValue) {
    clear_has_value();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::BamlValueTuple*>(_impl_.value_.tuple_value_);
    _impl_.value_.tuple_value_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline void BamlOutboundValue::unsafe_arena_set_allocated_tuple_value(
    ::baml_bridge::cffi::v1::BamlValueTuple* PROTOBUF_NULLABLE value) {
  clear_value();
  if (value) {
    set_has_tuple_value();
    _impl_.value_.tuple_value_ = reinterpret_cast<::google::protobuf::MessageLite*>(value);
  }
}
inline ::baml_bridge::cffi::v1::BamlValueTuple* PROTOBUF_NONNULL BamlOutboundValue::_internal_mutable_tuple_value() {
  if (value_case() != kTupleValue) {
    clear_value();
    set_has_tuple_value();
    _impl_.value_.tuple_value_ = reinterpret_cast<::google::protobuf::MessageLite*>(
        ::google::protobuf::MessageLite::DefaultConstruct<::baml_bridge::cffi::v1::BamlValueTuple>(GetArena()));
  }
  return reinterpret_cast<::baml_bridge::cffi::v1::BamlValueTuple*>(_impl_.value_.tuple_value_);
}
inline ::baml_bridge::cffi::v1::BamlValueTuple* PROTOBUF_NONNULL BamlOutboundValue::mutable_tuple_value()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::baml_bridge::cffi::v1::BamlValueTuple* _msg = _internal_mutable_tuple_value();
  return _msg;
}

inline bool BamlOutboundValue::has_value() const {
  return value_case() != VALUE_NOT_SET;
}
inline void BamlOutboundValue::clear_has_value() {
  _impl_._oneof_case_[0] = VALUE_NOT_SET;
}
inline BamlOutboundValue::ValueCase BamlOutboundValue::value_case() const {
  return BamlOutboundValue::ValueCase(_impl_._oneof_case_[0]);
}

inline void BamlOutboundHandle::clear_key() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.key_ = ::uint64_t{0u};
  _impl_._has_bits_[0] &= ~0x00000002u;
}
inline ::uint64_t BamlOutboundHandle::key() const {
  return _internal_key();
}
inline void BamlOutboundHandle::set_key(::uint64_t value) {
  _internal_set_key(value);
  _impl_._has_bits_[0] |= 0x00000002u;
}
inline ::uint64_t BamlOutboundHandle::_internal_key() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return _impl_.key_;
}
inline void BamlOutboundHandle::_internal_set_key(::uint64_t value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.key_ = value;
}

inline void BamlOutboundHandle::clear_handle_type() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.handle_type_ = 0;
  _impl_._has_bits_[0] &= ~0x00000008u;
}
inline ::baml_bridge::cffi::v1::BamlHandleType BamlOutboundHandle::handle_type() const {
  return _internal_handle_type();
}
inline void BamlOutboundHandle::set_handle_type(::baml_bridge::cffi::v1::BamlHandleType value) {
  _internal_set_handle_type(value);
  _impl_._has_bits_[0] |= 0x00000008u;
}
inline ::baml_bridge::cffi::v1::BamlHandleType BamlOutboundHandle::_internal_handle_type() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return static_cast<::baml_bridge::cffi::v1::BamlHandleType>(_impl_.handle_type_);
}
inline void BamlOutboundHandle::_internal_set_handle_type(::baml_bridge::cffi::v1::BamlHandleType value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.handle_type_ = value;
}

inline bool BamlOutboundHandle::has_ty() const {
  bool value = (_impl_._has_bits_[0] & 0x00000001u) != 0;
  PROTOBUF_ASSUME(!value || _impl_.ty_ != nullptr);
  return value;
}
inline const ::baml_bridge::cffi::v1::BamlTy& BamlOutboundHandle::_internal_ty() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  const ::baml_bridge::cffi::v1::BamlTy* p = _impl_.ty_;
  return p != nullptr ? *p : reinterpret_cast<const ::baml_bridge::cffi::v1::BamlTy&>(::baml_bridge::cffi::v1::_BamlTy_default_instance_);
}
inline const ::baml_bridge::cffi::v1::BamlTy& BamlOutboundHandle::ty() const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_ty();
}
inline void BamlOutboundHandle::unsafe_arena_set_allocated_ty(
    ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (GetArena() == nullptr) {
    delete reinterpret_cast<::google::protobuf::MessageLite*>(_impl_.ty_);
  }
  _impl_.ty_ = reinterpret_cast<::baml_bridge::cffi::v1::BamlTy*>(value);
  if (value != nullptr) {
    _impl_._has_bits_[0] |= 0x00000001u;
  } else {
    _impl_._has_bits_[0] &= ~0x00000001u;
  }
}
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE BamlOutboundHandle::release_ty() {
  ::google::protobuf::internal::TSanWrite(&_impl_);

  _impl_._has_bits_[0] &= ~0x00000001u;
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
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE BamlOutboundHandle::unsafe_arena_release_ty() {
  ::google::protobuf::internal::TSanWrite(&_impl_);

  _impl_._has_bits_[0] &= ~0x00000001u;
  ::baml_bridge::cffi::v1::BamlTy* temp = _impl_.ty_;
  _impl_.ty_ = nullptr;
  return temp;
}
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL BamlOutboundHandle::_internal_mutable_ty() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (_impl_.ty_ == nullptr) {
    auto* p = ::google::protobuf::MessageLite::DefaultConstruct<::baml_bridge::cffi::v1::BamlTy>(GetArena());
    _impl_.ty_ = reinterpret_cast<::baml_bridge::cffi::v1::BamlTy*>(p);
  }
  return _impl_.ty_;
}
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL BamlOutboundHandle::mutable_ty()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  _impl_._has_bits_[0] |= 0x00000001u;
  ::baml_bridge::cffi::v1::BamlTy* _msg = _internal_mutable_ty();
  return _msg;
}
inline void BamlOutboundHandle::set_allocated_ty(::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE value) {
  ::google::protobuf::Arena* message_arena = GetArena();
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (message_arena == nullptr) {
    delete reinterpret_cast<::google::protobuf::MessageLite*>(_impl_.ty_);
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

  _impl_.ty_ = reinterpret_cast<::baml_bridge::cffi::v1::BamlTy*>(value);
}

inline void BamlOutboundHandle::clear_pin() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.pin_ = ::uint64_t{0u};
  _impl_._has_bits_[0] &= ~0x00000004u;
}
inline ::uint64_t BamlOutboundHandle::pin() const {
  return _internal_pin();
}
inline void BamlOutboundHandle::set_pin(::uint64_t value) {
  _internal_set_pin(value);
  _impl_._has_bits_[0] |= 0x00000004u;
}
inline ::uint64_t BamlOutboundHandle::_internal_pin() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return _impl_.pin_;
}
inline void BamlOutboundHandle::_internal_set_pin(::uint64_t value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.pin_ = value;
}

inline bool BamlValueList::has_item_type() const {
  bool value = (_impl_._has_bits_[0] & 0x00000001u) != 0;
  PROTOBUF_ASSUME(!value || _impl_.item_type_ != nullptr);
  return value;
}
inline const ::baml_bridge::cffi::v1::BamlTy& BamlValueList::_internal_item_type() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  const ::baml_bridge::cffi::v1::BamlTy* p = _impl_.item_type_;
  return p != nullptr ? *p : reinterpret_cast<const ::baml_bridge::cffi::v1::BamlTy&>(::baml_bridge::cffi::v1::_BamlTy_default_instance_);
}
inline const ::baml_bridge::cffi::v1::BamlTy& BamlValueList::item_type() const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_item_type();
}
inline void BamlValueList::unsafe_arena_set_allocated_item_type(
    ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (GetArena() == nullptr) {
    delete reinterpret_cast<::google::protobuf::MessageLite*>(_impl_.item_type_);
  }
  _impl_.item_type_ = reinterpret_cast<::baml_bridge::cffi::v1::BamlTy*>(value);
  if (value != nullptr) {
    _impl_._has_bits_[0] |= 0x00000001u;
  } else {
    _impl_._has_bits_[0] &= ~0x00000001u;
  }
}
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE BamlValueList::release_item_type() {
  ::google::protobuf::internal::TSanWrite(&_impl_);

  _impl_._has_bits_[0] &= ~0x00000001u;
  ::baml_bridge::cffi::v1::BamlTy* released = _impl_.item_type_;
  _impl_.item_type_ = nullptr;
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
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE BamlValueList::unsafe_arena_release_item_type() {
  ::google::protobuf::internal::TSanWrite(&_impl_);

  _impl_._has_bits_[0] &= ~0x00000001u;
  ::baml_bridge::cffi::v1::BamlTy* temp = _impl_.item_type_;
  _impl_.item_type_ = nullptr;
  return temp;
}
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL BamlValueList::_internal_mutable_item_type() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (_impl_.item_type_ == nullptr) {
    auto* p = ::google::protobuf::MessageLite::DefaultConstruct<::baml_bridge::cffi::v1::BamlTy>(GetArena());
    _impl_.item_type_ = reinterpret_cast<::baml_bridge::cffi::v1::BamlTy*>(p);
  }
  return _impl_.item_type_;
}
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL BamlValueList::mutable_item_type()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  _impl_._has_bits_[0] |= 0x00000001u;
  ::baml_bridge::cffi::v1::BamlTy* _msg = _internal_mutable_item_type();
  return _msg;
}
inline void BamlValueList::set_allocated_item_type(::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE value) {
  ::google::protobuf::Arena* message_arena = GetArena();
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (message_arena == nullptr) {
    delete reinterpret_cast<::google::protobuf::MessageLite*>(_impl_.item_type_);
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

  _impl_.item_type_ = reinterpret_cast<::baml_bridge::cffi::v1::BamlTy*>(value);
}

inline int BamlValueList::_internal_items_size() const {
  return _internal_items().size();
}
inline int BamlValueList::items_size() const {
  return _internal_items_size();
}
inline void BamlValueList::clear_items() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.items_.Clear();
}
inline ::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NONNULL BamlValueList::mutable_items(int index)
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_mutable_items()->Mutable(index);
}
inline ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlOutboundValue>* PROTOBUF_NONNULL BamlValueList::mutable_items()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  return _internal_mutable_items();
}
inline const ::baml_bridge::cffi::v1::BamlOutboundValue& BamlValueList::items(int index) const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_items().Get(index);
}
inline ::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NONNULL BamlValueList::add_items()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::baml_bridge::cffi::v1::BamlOutboundValue* _add = _internal_mutable_items()->Add();
  return _add;
}
inline const ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlOutboundValue>& BamlValueList::items() const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_items();
}
inline const ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlOutboundValue>&
BamlValueList::_internal_items() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return _impl_.items_;
}
inline ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlOutboundValue>* PROTOBUF_NONNULL
BamlValueList::_internal_mutable_items() {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return &_impl_.items_;
}

inline int BamlValueTuple::_internal_items_size() const {
  return _internal_items().size();
}
inline int BamlValueTuple::items_size() const {
  return _internal_items_size();
}
inline void BamlValueTuple::clear_items() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.items_.Clear();
}
inline ::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NONNULL BamlValueTuple::mutable_items(int index)
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_mutable_items()->Mutable(index);
}
inline ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlOutboundValue>* PROTOBUF_NONNULL BamlValueTuple::mutable_items()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  return _internal_mutable_items();
}
inline const ::baml_bridge::cffi::v1::BamlOutboundValue& BamlValueTuple::items(int index) const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_items().Get(index);
}
inline ::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NONNULL BamlValueTuple::add_items()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::baml_bridge::cffi::v1::BamlOutboundValue* _add = _internal_mutable_items()->Add();
  return _add;
}
inline const ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlOutboundValue>& BamlValueTuple::items() const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_items();
}
inline const ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlOutboundValue>&
BamlValueTuple::_internal_items() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return _impl_.items_;
}
inline ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlOutboundValue>* PROTOBUF_NONNULL
BamlValueTuple::_internal_mutable_items() {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return &_impl_.items_;
}

inline bool BamlValueTuple::has_tuple_type() const {
  bool value = (_impl_._has_bits_[0] & 0x00000001u) != 0;
  PROTOBUF_ASSUME(!value || _impl_.tuple_type_ != nullptr);
  return value;
}
inline const ::baml_bridge::cffi::v1::BamlTy& BamlValueTuple::_internal_tuple_type() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  const ::baml_bridge::cffi::v1::BamlTy* p = _impl_.tuple_type_;
  return p != nullptr ? *p : reinterpret_cast<const ::baml_bridge::cffi::v1::BamlTy&>(::baml_bridge::cffi::v1::_BamlTy_default_instance_);
}
inline const ::baml_bridge::cffi::v1::BamlTy& BamlValueTuple::tuple_type() const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_tuple_type();
}
inline void BamlValueTuple::unsafe_arena_set_allocated_tuple_type(
    ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (GetArena() == nullptr) {
    delete reinterpret_cast<::google::protobuf::MessageLite*>(_impl_.tuple_type_);
  }
  _impl_.tuple_type_ = reinterpret_cast<::baml_bridge::cffi::v1::BamlTy*>(value);
  if (value != nullptr) {
    _impl_._has_bits_[0] |= 0x00000001u;
  } else {
    _impl_._has_bits_[0] &= ~0x00000001u;
  }
}
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE BamlValueTuple::release_tuple_type() {
  ::google::protobuf::internal::TSanWrite(&_impl_);

  _impl_._has_bits_[0] &= ~0x00000001u;
  ::baml_bridge::cffi::v1::BamlTy* released = _impl_.tuple_type_;
  _impl_.tuple_type_ = nullptr;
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
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE BamlValueTuple::unsafe_arena_release_tuple_type() {
  ::google::protobuf::internal::TSanWrite(&_impl_);

  _impl_._has_bits_[0] &= ~0x00000001u;
  ::baml_bridge::cffi::v1::BamlTy* temp = _impl_.tuple_type_;
  _impl_.tuple_type_ = nullptr;
  return temp;
}
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL BamlValueTuple::_internal_mutable_tuple_type() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (_impl_.tuple_type_ == nullptr) {
    auto* p = ::google::protobuf::MessageLite::DefaultConstruct<::baml_bridge::cffi::v1::BamlTy>(GetArena());
    _impl_.tuple_type_ = reinterpret_cast<::baml_bridge::cffi::v1::BamlTy*>(p);
  }
  return _impl_.tuple_type_;
}
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL BamlValueTuple::mutable_tuple_type()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  _impl_._has_bits_[0] |= 0x00000001u;
  ::baml_bridge::cffi::v1::BamlTy* _msg = _internal_mutable_tuple_type();
  return _msg;
}
inline void BamlValueTuple::set_allocated_tuple_type(::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE value) {
  ::google::protobuf::Arena* message_arena = GetArena();
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (message_arena == nullptr) {
    delete reinterpret_cast<::google::protobuf::MessageLite*>(_impl_.tuple_type_);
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

  _impl_.tuple_type_ = reinterpret_cast<::baml_bridge::cffi::v1::BamlTy*>(value);
}

inline void BamlOutboundMapEntry::clear_key() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.key_.ClearToEmpty();
  _impl_._has_bits_[0] &= ~0x00000001u;
}
inline const ::std::string& BamlOutboundMapEntry::key() const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_key();
}
template <typename Arg_, typename... Args_>
PROTOBUF_ALWAYS_INLINE void BamlOutboundMapEntry::set_key(Arg_&& arg, Args_... args) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_._has_bits_[0] |= 0x00000001u;
  _impl_.key_.Set(static_cast<Arg_&&>(arg), args..., GetArena());
}
inline ::std::string* PROTOBUF_NONNULL BamlOutboundMapEntry::mutable_key()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::std::string* _s = _internal_mutable_key();
  return _s;
}
inline const ::std::string& BamlOutboundMapEntry::_internal_key() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return _impl_.key_.Get();
}
inline void BamlOutboundMapEntry::_internal_set_key(const ::std::string& value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_._has_bits_[0] |= 0x00000001u;
  _impl_.key_.Set(value, GetArena());
}
inline ::std::string* PROTOBUF_NONNULL BamlOutboundMapEntry::_internal_mutable_key() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_._has_bits_[0] |= 0x00000001u;
  return _impl_.key_.Mutable( GetArena());
}
inline ::std::string* PROTOBUF_NULLABLE BamlOutboundMapEntry::release_key() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if ((_impl_._has_bits_[0] & 0x00000001u) == 0) {
    return nullptr;
  }
  _impl_._has_bits_[0] &= ~0x00000001u;
  auto* released = _impl_.key_.Release();
  if (::google::protobuf::internal::DebugHardenForceCopyDefaultString()) {
    _impl_.key_.Set("", GetArena());
  }
  return released;
}
inline void BamlOutboundMapEntry::set_allocated_key(::std::string* PROTOBUF_NULLABLE value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value != nullptr) {
    _impl_._has_bits_[0] |= 0x00000001u;
  } else {
    _impl_._has_bits_[0] &= ~0x00000001u;
  }
  _impl_.key_.SetAllocated(value, GetArena());
  if (::google::protobuf::internal::DebugHardenForceCopyDefaultString() && _impl_.key_.IsDefault()) {
    _impl_.key_.Set("", GetArena());
  }
}

inline bool BamlOutboundMapEntry::has_value() const {
  bool value = (_impl_._has_bits_[0] & 0x00000002u) != 0;
  PROTOBUF_ASSUME(!value || _impl_.value_ != nullptr);
  return value;
}
inline void BamlOutboundMapEntry::clear_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (_impl_.value_ != nullptr) _impl_.value_->Clear();
  _impl_._has_bits_[0] &= ~0x00000002u;
}
inline const ::baml_bridge::cffi::v1::BamlOutboundValue& BamlOutboundMapEntry::_internal_value() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  const ::baml_bridge::cffi::v1::BamlOutboundValue* p = _impl_.value_;
  return p != nullptr ? *p : reinterpret_cast<const ::baml_bridge::cffi::v1::BamlOutboundValue&>(::baml_bridge::cffi::v1::_BamlOutboundValue_default_instance_);
}
inline const ::baml_bridge::cffi::v1::BamlOutboundValue& BamlOutboundMapEntry::value() const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_value();
}
inline void BamlOutboundMapEntry::unsafe_arena_set_allocated_value(
    ::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NULLABLE value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (GetArena() == nullptr) {
    delete reinterpret_cast<::google::protobuf::MessageLite*>(_impl_.value_);
  }
  _impl_.value_ = reinterpret_cast<::baml_bridge::cffi::v1::BamlOutboundValue*>(value);
  if (value != nullptr) {
    _impl_._has_bits_[0] |= 0x00000002u;
  } else {
    _impl_._has_bits_[0] &= ~0x00000002u;
  }
}
inline ::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NULLABLE BamlOutboundMapEntry::release_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);

  _impl_._has_bits_[0] &= ~0x00000002u;
  ::baml_bridge::cffi::v1::BamlOutboundValue* released = _impl_.value_;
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
inline ::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NULLABLE BamlOutboundMapEntry::unsafe_arena_release_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);

  _impl_._has_bits_[0] &= ~0x00000002u;
  ::baml_bridge::cffi::v1::BamlOutboundValue* temp = _impl_.value_;
  _impl_.value_ = nullptr;
  return temp;
}
inline ::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NONNULL BamlOutboundMapEntry::_internal_mutable_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (_impl_.value_ == nullptr) {
    auto* p = ::google::protobuf::MessageLite::DefaultConstruct<::baml_bridge::cffi::v1::BamlOutboundValue>(GetArena());
    _impl_.value_ = reinterpret_cast<::baml_bridge::cffi::v1::BamlOutboundValue*>(p);
  }
  return _impl_.value_;
}
inline ::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NONNULL BamlOutboundMapEntry::mutable_value()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  _impl_._has_bits_[0] |= 0x00000002u;
  ::baml_bridge::cffi::v1::BamlOutboundValue* _msg = _internal_mutable_value();
  return _msg;
}
inline void BamlOutboundMapEntry::set_allocated_value(::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NULLABLE value) {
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

  _impl_.value_ = reinterpret_cast<::baml_bridge::cffi::v1::BamlOutboundValue*>(value);
}

inline bool BamlValueMap::has_key_type() const {
  bool value = (_impl_._has_bits_[0] & 0x00000001u) != 0;
  PROTOBUF_ASSUME(!value || _impl_.key_type_ != nullptr);
  return value;
}
inline const ::baml_bridge::cffi::v1::BamlTy& BamlValueMap::_internal_key_type() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  const ::baml_bridge::cffi::v1::BamlTy* p = _impl_.key_type_;
  return p != nullptr ? *p : reinterpret_cast<const ::baml_bridge::cffi::v1::BamlTy&>(::baml_bridge::cffi::v1::_BamlTy_default_instance_);
}
inline const ::baml_bridge::cffi::v1::BamlTy& BamlValueMap::key_type() const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_key_type();
}
inline void BamlValueMap::unsafe_arena_set_allocated_key_type(
    ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (GetArena() == nullptr) {
    delete reinterpret_cast<::google::protobuf::MessageLite*>(_impl_.key_type_);
  }
  _impl_.key_type_ = reinterpret_cast<::baml_bridge::cffi::v1::BamlTy*>(value);
  if (value != nullptr) {
    _impl_._has_bits_[0] |= 0x00000001u;
  } else {
    _impl_._has_bits_[0] &= ~0x00000001u;
  }
}
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE BamlValueMap::release_key_type() {
  ::google::protobuf::internal::TSanWrite(&_impl_);

  _impl_._has_bits_[0] &= ~0x00000001u;
  ::baml_bridge::cffi::v1::BamlTy* released = _impl_.key_type_;
  _impl_.key_type_ = nullptr;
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
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE BamlValueMap::unsafe_arena_release_key_type() {
  ::google::protobuf::internal::TSanWrite(&_impl_);

  _impl_._has_bits_[0] &= ~0x00000001u;
  ::baml_bridge::cffi::v1::BamlTy* temp = _impl_.key_type_;
  _impl_.key_type_ = nullptr;
  return temp;
}
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL BamlValueMap::_internal_mutable_key_type() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (_impl_.key_type_ == nullptr) {
    auto* p = ::google::protobuf::MessageLite::DefaultConstruct<::baml_bridge::cffi::v1::BamlTy>(GetArena());
    _impl_.key_type_ = reinterpret_cast<::baml_bridge::cffi::v1::BamlTy*>(p);
  }
  return _impl_.key_type_;
}
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL BamlValueMap::mutable_key_type()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  _impl_._has_bits_[0] |= 0x00000001u;
  ::baml_bridge::cffi::v1::BamlTy* _msg = _internal_mutable_key_type();
  return _msg;
}
inline void BamlValueMap::set_allocated_key_type(::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE value) {
  ::google::protobuf::Arena* message_arena = GetArena();
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (message_arena == nullptr) {
    delete reinterpret_cast<::google::protobuf::MessageLite*>(_impl_.key_type_);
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

  _impl_.key_type_ = reinterpret_cast<::baml_bridge::cffi::v1::BamlTy*>(value);
}

inline bool BamlValueMap::has_value_type() const {
  bool value = (_impl_._has_bits_[0] & 0x00000002u) != 0;
  PROTOBUF_ASSUME(!value || _impl_.value_type_ != nullptr);
  return value;
}
inline const ::baml_bridge::cffi::v1::BamlTy& BamlValueMap::_internal_value_type() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  const ::baml_bridge::cffi::v1::BamlTy* p = _impl_.value_type_;
  return p != nullptr ? *p : reinterpret_cast<const ::baml_bridge::cffi::v1::BamlTy&>(::baml_bridge::cffi::v1::_BamlTy_default_instance_);
}
inline const ::baml_bridge::cffi::v1::BamlTy& BamlValueMap::value_type() const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_value_type();
}
inline void BamlValueMap::unsafe_arena_set_allocated_value_type(
    ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (GetArena() == nullptr) {
    delete reinterpret_cast<::google::protobuf::MessageLite*>(_impl_.value_type_);
  }
  _impl_.value_type_ = reinterpret_cast<::baml_bridge::cffi::v1::BamlTy*>(value);
  if (value != nullptr) {
    _impl_._has_bits_[0] |= 0x00000002u;
  } else {
    _impl_._has_bits_[0] &= ~0x00000002u;
  }
}
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE BamlValueMap::release_value_type() {
  ::google::protobuf::internal::TSanWrite(&_impl_);

  _impl_._has_bits_[0] &= ~0x00000002u;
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
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE BamlValueMap::unsafe_arena_release_value_type() {
  ::google::protobuf::internal::TSanWrite(&_impl_);

  _impl_._has_bits_[0] &= ~0x00000002u;
  ::baml_bridge::cffi::v1::BamlTy* temp = _impl_.value_type_;
  _impl_.value_type_ = nullptr;
  return temp;
}
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL BamlValueMap::_internal_mutable_value_type() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (_impl_.value_type_ == nullptr) {
    auto* p = ::google::protobuf::MessageLite::DefaultConstruct<::baml_bridge::cffi::v1::BamlTy>(GetArena());
    _impl_.value_type_ = reinterpret_cast<::baml_bridge::cffi::v1::BamlTy*>(p);
  }
  return _impl_.value_type_;
}
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL BamlValueMap::mutable_value_type()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  _impl_._has_bits_[0] |= 0x00000002u;
  ::baml_bridge::cffi::v1::BamlTy* _msg = _internal_mutable_value_type();
  return _msg;
}
inline void BamlValueMap::set_allocated_value_type(::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE value) {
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
    _impl_._has_bits_[0] |= 0x00000002u;
  } else {
    _impl_._has_bits_[0] &= ~0x00000002u;
  }

  _impl_.value_type_ = reinterpret_cast<::baml_bridge::cffi::v1::BamlTy*>(value);
}

inline int BamlValueMap::_internal_entries_size() const {
  return _internal_entries().size();
}
inline int BamlValueMap::entries_size() const {
  return _internal_entries_size();
}
inline void BamlValueMap::clear_entries() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.entries_.Clear();
}
inline ::baml_bridge::cffi::v1::BamlOutboundMapEntry* PROTOBUF_NONNULL BamlValueMap::mutable_entries(int index)
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_mutable_entries()->Mutable(index);
}
inline ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlOutboundMapEntry>* PROTOBUF_NONNULL BamlValueMap::mutable_entries()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  return _internal_mutable_entries();
}
inline const ::baml_bridge::cffi::v1::BamlOutboundMapEntry& BamlValueMap::entries(int index) const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_entries().Get(index);
}
inline ::baml_bridge::cffi::v1::BamlOutboundMapEntry* PROTOBUF_NONNULL BamlValueMap::add_entries()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::baml_bridge::cffi::v1::BamlOutboundMapEntry* _add = _internal_mutable_entries()->Add();
  return _add;
}
inline const ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlOutboundMapEntry>& BamlValueMap::entries() const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_entries();
}
inline const ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlOutboundMapEntry>&
BamlValueMap::_internal_entries() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return _impl_.entries_;
}
inline ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlOutboundMapEntry>* PROTOBUF_NONNULL
BamlValueMap::_internal_mutable_entries() {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return &_impl_.entries_;
}

inline void BamlValueClass::clear_name() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.name_.ClearToEmpty();
  _impl_._has_bits_[0] &= ~0x00000001u;
}
inline const ::std::string& BamlValueClass::name() const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_name();
}
template <typename Arg_, typename... Args_>
PROTOBUF_ALWAYS_INLINE void BamlValueClass::set_name(Arg_&& arg, Args_... args) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_._has_bits_[0] |= 0x00000001u;
  _impl_.name_.Set(static_cast<Arg_&&>(arg), args..., GetArena());
}
inline ::std::string* PROTOBUF_NONNULL BamlValueClass::mutable_name()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::std::string* _s = _internal_mutable_name();
  return _s;
}
inline const ::std::string& BamlValueClass::_internal_name() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return _impl_.name_.Get();
}
inline void BamlValueClass::_internal_set_name(const ::std::string& value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_._has_bits_[0] |= 0x00000001u;
  _impl_.name_.Set(value, GetArena());
}
inline ::std::string* PROTOBUF_NONNULL BamlValueClass::_internal_mutable_name() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_._has_bits_[0] |= 0x00000001u;
  return _impl_.name_.Mutable( GetArena());
}
inline ::std::string* PROTOBUF_NULLABLE BamlValueClass::release_name() {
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
inline void BamlValueClass::set_allocated_name(::std::string* PROTOBUF_NULLABLE value) {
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

inline int BamlValueClass::_internal_fields_size() const {
  return _internal_fields().size();
}
inline int BamlValueClass::fields_size() const {
  return _internal_fields_size();
}
inline void BamlValueClass::clear_fields() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.fields_.Clear();
}
inline ::baml_bridge::cffi::v1::BamlOutboundMapEntry* PROTOBUF_NONNULL BamlValueClass::mutable_fields(int index)
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_mutable_fields()->Mutable(index);
}
inline ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlOutboundMapEntry>* PROTOBUF_NONNULL BamlValueClass::mutable_fields()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  return _internal_mutable_fields();
}
inline const ::baml_bridge::cffi::v1::BamlOutboundMapEntry& BamlValueClass::fields(int index) const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_fields().Get(index);
}
inline ::baml_bridge::cffi::v1::BamlOutboundMapEntry* PROTOBUF_NONNULL BamlValueClass::add_fields()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::baml_bridge::cffi::v1::BamlOutboundMapEntry* _add = _internal_mutable_fields()->Add();
  return _add;
}
inline const ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlOutboundMapEntry>& BamlValueClass::fields() const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_fields();
}
inline const ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlOutboundMapEntry>&
BamlValueClass::_internal_fields() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return _impl_.fields_;
}
inline ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlOutboundMapEntry>* PROTOBUF_NONNULL
BamlValueClass::_internal_mutable_fields() {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return &_impl_.fields_;
}

inline int BamlValueClass::_internal_type_args_size() const {
  return _internal_type_args().size();
}
inline int BamlValueClass::type_args_size() const {
  return _internal_type_args_size();
}
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL BamlValueClass::mutable_type_args(int index)
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_mutable_type_args()->Mutable(index);
}
inline ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlTy>* PROTOBUF_NONNULL BamlValueClass::mutable_type_args()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  return _internal_mutable_type_args();
}
inline const ::baml_bridge::cffi::v1::BamlTy& BamlValueClass::type_args(int index) const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_type_args().Get(index);
}
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL BamlValueClass::add_type_args()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::baml_bridge::cffi::v1::BamlTy* _add = _internal_mutable_type_args()->Add();
  return _add;
}
inline const ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlTy>& BamlValueClass::type_args() const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_type_args();
}
inline const ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlTy>&
BamlValueClass::_internal_type_args() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return _impl_.type_args_;
}
inline ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlTy>* PROTOBUF_NONNULL
BamlValueClass::_internal_mutable_type_args() {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return &_impl_.type_args_;
}

inline void BamlValueEnum::clear_name() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.name_.ClearToEmpty();
  _impl_._has_bits_[0] &= ~0x00000001u;
}
inline const ::std::string& BamlValueEnum::name() const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_name();
}
template <typename Arg_, typename... Args_>
PROTOBUF_ALWAYS_INLINE void BamlValueEnum::set_name(Arg_&& arg, Args_... args) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_._has_bits_[0] |= 0x00000001u;
  _impl_.name_.Set(static_cast<Arg_&&>(arg), args..., GetArena());
}
inline ::std::string* PROTOBUF_NONNULL BamlValueEnum::mutable_name()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::std::string* _s = _internal_mutable_name();
  return _s;
}
inline const ::std::string& BamlValueEnum::_internal_name() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return _impl_.name_.Get();
}
inline void BamlValueEnum::_internal_set_name(const ::std::string& value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_._has_bits_[0] |= 0x00000001u;
  _impl_.name_.Set(value, GetArena());
}
inline ::std::string* PROTOBUF_NONNULL BamlValueEnum::_internal_mutable_name() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_._has_bits_[0] |= 0x00000001u;
  return _impl_.name_.Mutable( GetArena());
}
inline ::std::string* PROTOBUF_NULLABLE BamlValueEnum::release_name() {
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
inline void BamlValueEnum::set_allocated_name(::std::string* PROTOBUF_NULLABLE value) {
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

inline void BamlValueEnum::clear_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.value_.ClearToEmpty();
  _impl_._has_bits_[0] &= ~0x00000002u;
}
inline const ::std::string& BamlValueEnum::value() const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_value();
}
template <typename Arg_, typename... Args_>
PROTOBUF_ALWAYS_INLINE void BamlValueEnum::set_value(Arg_&& arg, Args_... args) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_._has_bits_[0] |= 0x00000002u;
  _impl_.value_.Set(static_cast<Arg_&&>(arg), args..., GetArena());
}
inline ::std::string* PROTOBUF_NONNULL BamlValueEnum::mutable_value()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::std::string* _s = _internal_mutable_value();
  return _s;
}
inline const ::std::string& BamlValueEnum::_internal_value() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return _impl_.value_.Get();
}
inline void BamlValueEnum::_internal_set_value(const ::std::string& value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_._has_bits_[0] |= 0x00000002u;
  _impl_.value_.Set(value, GetArena());
}
inline ::std::string* PROTOBUF_NONNULL BamlValueEnum::_internal_mutable_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_._has_bits_[0] |= 0x00000002u;
  return _impl_.value_.Mutable( GetArena());
}
inline ::std::string* PROTOBUF_NULLABLE BamlValueEnum::release_value() {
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
inline void BamlValueEnum::set_allocated_value(::std::string* PROTOBUF_NULLABLE value) {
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

inline void BamlValueEnum::clear_is_dynamic() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.is_dynamic_ = false;
  _impl_._has_bits_[0] &= ~0x00000004u;
}
inline bool BamlValueEnum::is_dynamic() const {
  return _internal_is_dynamic();
}
inline void BamlValueEnum::set_is_dynamic(bool value) {
  _internal_set_is_dynamic(value);
  _impl_._has_bits_[0] |= 0x00000004u;
}
inline bool BamlValueEnum::_internal_is_dynamic() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return _impl_.is_dynamic_;
}
inline void BamlValueEnum::_internal_set_is_dynamic(bool value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.is_dynamic_ = value;
}

inline void BamlValueUnionVariant::clear_name() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.name_.ClearToEmpty();
  _impl_._has_bits_[0] &= ~0x00000001u;
}
inline const ::std::string& BamlValueUnionVariant::name() const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_name();
}
template <typename Arg_, typename... Args_>
PROTOBUF_ALWAYS_INLINE void BamlValueUnionVariant::set_name(Arg_&& arg, Args_... args) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_._has_bits_[0] |= 0x00000001u;
  _impl_.name_.Set(static_cast<Arg_&&>(arg), args..., GetArena());
}
inline ::std::string* PROTOBUF_NONNULL BamlValueUnionVariant::mutable_name()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::std::string* _s = _internal_mutable_name();
  return _s;
}
inline const ::std::string& BamlValueUnionVariant::_internal_name() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return _impl_.name_.Get();
}
inline void BamlValueUnionVariant::_internal_set_name(const ::std::string& value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_._has_bits_[0] |= 0x00000001u;
  _impl_.name_.Set(value, GetArena());
}
inline ::std::string* PROTOBUF_NONNULL BamlValueUnionVariant::_internal_mutable_name() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_._has_bits_[0] |= 0x00000001u;
  return _impl_.name_.Mutable( GetArena());
}
inline ::std::string* PROTOBUF_NULLABLE BamlValueUnionVariant::release_name() {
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
inline void BamlValueUnionVariant::set_allocated_name(::std::string* PROTOBUF_NULLABLE value) {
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

inline void BamlValueUnionVariant::clear_is_optional() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.is_optional_ = false;
  _impl_._has_bits_[0] &= ~0x00000010u;
}
inline bool BamlValueUnionVariant::is_optional() const {
  return _internal_is_optional();
}
inline void BamlValueUnionVariant::set_is_optional(bool value) {
  _internal_set_is_optional(value);
  _impl_._has_bits_[0] |= 0x00000010u;
}
inline bool BamlValueUnionVariant::_internal_is_optional() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return _impl_.is_optional_;
}
inline void BamlValueUnionVariant::_internal_set_is_optional(bool value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.is_optional_ = value;
}

inline void BamlValueUnionVariant::clear_is_single_pattern() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.is_single_pattern_ = false;
  _impl_._has_bits_[0] &= ~0x00000020u;
}
inline bool BamlValueUnionVariant::is_single_pattern() const {
  return _internal_is_single_pattern();
}
inline void BamlValueUnionVariant::set_is_single_pattern(bool value) {
  _internal_set_is_single_pattern(value);
  _impl_._has_bits_[0] |= 0x00000020u;
}
inline bool BamlValueUnionVariant::_internal_is_single_pattern() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return _impl_.is_single_pattern_;
}
inline void BamlValueUnionVariant::_internal_set_is_single_pattern(bool value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.is_single_pattern_ = value;
}

inline bool BamlValueUnionVariant::has_self_type() const {
  bool value = (_impl_._has_bits_[0] & 0x00000004u) != 0;
  PROTOBUF_ASSUME(!value || _impl_.self_type_ != nullptr);
  return value;
}
inline const ::baml_bridge::cffi::v1::BamlTy& BamlValueUnionVariant::_internal_self_type() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  const ::baml_bridge::cffi::v1::BamlTy* p = _impl_.self_type_;
  return p != nullptr ? *p : reinterpret_cast<const ::baml_bridge::cffi::v1::BamlTy&>(::baml_bridge::cffi::v1::_BamlTy_default_instance_);
}
inline const ::baml_bridge::cffi::v1::BamlTy& BamlValueUnionVariant::self_type() const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_self_type();
}
inline void BamlValueUnionVariant::unsafe_arena_set_allocated_self_type(
    ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (GetArena() == nullptr) {
    delete reinterpret_cast<::google::protobuf::MessageLite*>(_impl_.self_type_);
  }
  _impl_.self_type_ = reinterpret_cast<::baml_bridge::cffi::v1::BamlTy*>(value);
  if (value != nullptr) {
    _impl_._has_bits_[0] |= 0x00000004u;
  } else {
    _impl_._has_bits_[0] &= ~0x00000004u;
  }
}
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE BamlValueUnionVariant::release_self_type() {
  ::google::protobuf::internal::TSanWrite(&_impl_);

  _impl_._has_bits_[0] &= ~0x00000004u;
  ::baml_bridge::cffi::v1::BamlTy* released = _impl_.self_type_;
  _impl_.self_type_ = nullptr;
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
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE BamlValueUnionVariant::unsafe_arena_release_self_type() {
  ::google::protobuf::internal::TSanWrite(&_impl_);

  _impl_._has_bits_[0] &= ~0x00000004u;
  ::baml_bridge::cffi::v1::BamlTy* temp = _impl_.self_type_;
  _impl_.self_type_ = nullptr;
  return temp;
}
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL BamlValueUnionVariant::_internal_mutable_self_type() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (_impl_.self_type_ == nullptr) {
    auto* p = ::google::protobuf::MessageLite::DefaultConstruct<::baml_bridge::cffi::v1::BamlTy>(GetArena());
    _impl_.self_type_ = reinterpret_cast<::baml_bridge::cffi::v1::BamlTy*>(p);
  }
  return _impl_.self_type_;
}
inline ::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NONNULL BamlValueUnionVariant::mutable_self_type()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  _impl_._has_bits_[0] |= 0x00000004u;
  ::baml_bridge::cffi::v1::BamlTy* _msg = _internal_mutable_self_type();
  return _msg;
}
inline void BamlValueUnionVariant::set_allocated_self_type(::baml_bridge::cffi::v1::BamlTy* PROTOBUF_NULLABLE value) {
  ::google::protobuf::Arena* message_arena = GetArena();
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (message_arena == nullptr) {
    delete reinterpret_cast<::google::protobuf::MessageLite*>(_impl_.self_type_);
  }

  if (value != nullptr) {
    ::google::protobuf::Arena* submessage_arena = reinterpret_cast<::google::protobuf::MessageLite*>(value)->GetArena();
    if (message_arena != submessage_arena) {
      value = ::google::protobuf::internal::GetOwnedMessage(message_arena, value, submessage_arena);
    }
    _impl_._has_bits_[0] |= 0x00000004u;
  } else {
    _impl_._has_bits_[0] &= ~0x00000004u;
  }

  _impl_.self_type_ = reinterpret_cast<::baml_bridge::cffi::v1::BamlTy*>(value);
}

inline void BamlValueUnionVariant::clear_value_option_name() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.value_option_name_.ClearToEmpty();
  _impl_._has_bits_[0] &= ~0x00000002u;
}
inline const ::std::string& BamlValueUnionVariant::value_option_name() const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_value_option_name();
}
template <typename Arg_, typename... Args_>
PROTOBUF_ALWAYS_INLINE void BamlValueUnionVariant::set_value_option_name(Arg_&& arg, Args_... args) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_._has_bits_[0] |= 0x00000002u;
  _impl_.value_option_name_.Set(static_cast<Arg_&&>(arg), args..., GetArena());
}
inline ::std::string* PROTOBUF_NONNULL BamlValueUnionVariant::mutable_value_option_name()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::std::string* _s = _internal_mutable_value_option_name();
  return _s;
}
inline const ::std::string& BamlValueUnionVariant::_internal_value_option_name() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return _impl_.value_option_name_.Get();
}
inline void BamlValueUnionVariant::_internal_set_value_option_name(const ::std::string& value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_._has_bits_[0] |= 0x00000002u;
  _impl_.value_option_name_.Set(value, GetArena());
}
inline ::std::string* PROTOBUF_NONNULL BamlValueUnionVariant::_internal_mutable_value_option_name() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_._has_bits_[0] |= 0x00000002u;
  return _impl_.value_option_name_.Mutable( GetArena());
}
inline ::std::string* PROTOBUF_NULLABLE BamlValueUnionVariant::release_value_option_name() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if ((_impl_._has_bits_[0] & 0x00000002u) == 0) {
    return nullptr;
  }
  _impl_._has_bits_[0] &= ~0x00000002u;
  auto* released = _impl_.value_option_name_.Release();
  if (::google::protobuf::internal::DebugHardenForceCopyDefaultString()) {
    _impl_.value_option_name_.Set("", GetArena());
  }
  return released;
}
inline void BamlValueUnionVariant::set_allocated_value_option_name(::std::string* PROTOBUF_NULLABLE value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value != nullptr) {
    _impl_._has_bits_[0] |= 0x00000002u;
  } else {
    _impl_._has_bits_[0] &= ~0x00000002u;
  }
  _impl_.value_option_name_.SetAllocated(value, GetArena());
  if (::google::protobuf::internal::DebugHardenForceCopyDefaultString() && _impl_.value_option_name_.IsDefault()) {
    _impl_.value_option_name_.Set("", GetArena());
  }
}

inline bool BamlValueUnionVariant::has_value() const {
  bool value = (_impl_._has_bits_[0] & 0x00000008u) != 0;
  PROTOBUF_ASSUME(!value || _impl_.value_ != nullptr);
  return value;
}
inline void BamlValueUnionVariant::clear_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (_impl_.value_ != nullptr) _impl_.value_->Clear();
  _impl_._has_bits_[0] &= ~0x00000008u;
}
inline const ::baml_bridge::cffi::v1::BamlOutboundValue& BamlValueUnionVariant::_internal_value() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  const ::baml_bridge::cffi::v1::BamlOutboundValue* p = _impl_.value_;
  return p != nullptr ? *p : reinterpret_cast<const ::baml_bridge::cffi::v1::BamlOutboundValue&>(::baml_bridge::cffi::v1::_BamlOutboundValue_default_instance_);
}
inline const ::baml_bridge::cffi::v1::BamlOutboundValue& BamlValueUnionVariant::value() const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_value();
}
inline void BamlValueUnionVariant::unsafe_arena_set_allocated_value(
    ::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NULLABLE value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (GetArena() == nullptr) {
    delete reinterpret_cast<::google::protobuf::MessageLite*>(_impl_.value_);
  }
  _impl_.value_ = reinterpret_cast<::baml_bridge::cffi::v1::BamlOutboundValue*>(value);
  if (value != nullptr) {
    _impl_._has_bits_[0] |= 0x00000008u;
  } else {
    _impl_._has_bits_[0] &= ~0x00000008u;
  }
}
inline ::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NULLABLE BamlValueUnionVariant::release_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);

  _impl_._has_bits_[0] &= ~0x00000008u;
  ::baml_bridge::cffi::v1::BamlOutboundValue* released = _impl_.value_;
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
inline ::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NULLABLE BamlValueUnionVariant::unsafe_arena_release_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);

  _impl_._has_bits_[0] &= ~0x00000008u;
  ::baml_bridge::cffi::v1::BamlOutboundValue* temp = _impl_.value_;
  _impl_.value_ = nullptr;
  return temp;
}
inline ::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NONNULL BamlValueUnionVariant::_internal_mutable_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (_impl_.value_ == nullptr) {
    auto* p = ::google::protobuf::MessageLite::DefaultConstruct<::baml_bridge::cffi::v1::BamlOutboundValue>(GetArena());
    _impl_.value_ = reinterpret_cast<::baml_bridge::cffi::v1::BamlOutboundValue*>(p);
  }
  return _impl_.value_;
}
inline ::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NONNULL BamlValueUnionVariant::mutable_value()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  _impl_._has_bits_[0] |= 0x00000008u;
  ::baml_bridge::cffi::v1::BamlOutboundValue* _msg = _internal_mutable_value();
  return _msg;
}
inline void BamlValueUnionVariant::set_allocated_value(::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NULLABLE value) {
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
    _impl_._has_bits_[0] |= 0x00000008u;
  } else {
    _impl_._has_bits_[0] &= ~0x00000008u;
  }

  _impl_.value_ = reinterpret_cast<::baml_bridge::cffi::v1::BamlOutboundValue*>(value);
}

inline bool BamlValueUnionVariant::has_selected_option_index() const {
  bool value = (_impl_._has_bits_[0] & 0x00000040u) != 0;
  return value;
}
inline void BamlValueUnionVariant::clear_selected_option_index() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.selected_option_index_ = 0u;
  _impl_._has_bits_[0] &= ~0x00000040u;
}
inline ::uint32_t BamlValueUnionVariant::selected_option_index() const {
  return _internal_selected_option_index();
}
inline void BamlValueUnionVariant::set_selected_option_index(::uint32_t value) {
  _internal_set_selected_option_index(value);
  _impl_._has_bits_[0] |= 0x00000040u;
}
inline ::uint32_t BamlValueUnionVariant::_internal_selected_option_index() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return _impl_.selected_option_index_;
}
inline void BamlValueUnionVariant::_internal_set_selected_option_index(::uint32_t value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.selected_option_index_ = value;
}

inline void BamlValueMedia::clear_media() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.media_ = 0;
  _impl_._has_bits_[0] &= ~0x00000002u;
}
inline ::baml_bridge::cffi::v1::MediaTypeEnum BamlValueMedia::media() const {
  return _internal_media();
}
inline void BamlValueMedia::set_media(::baml_bridge::cffi::v1::MediaTypeEnum value) {
  _internal_set_media(value);
  _impl_._has_bits_[0] |= 0x00000002u;
}
inline ::baml_bridge::cffi::v1::MediaTypeEnum BamlValueMedia::_internal_media() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return static_cast<::baml_bridge::cffi::v1::MediaTypeEnum>(_impl_.media_);
}
inline void BamlValueMedia::_internal_set_media(::baml_bridge::cffi::v1::MediaTypeEnum value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.media_ = value;
}

inline bool BamlValueMedia::has_mime_type() const {
  bool value = (_impl_._has_bits_[0] & 0x00000001u) != 0;
  return value;
}
inline void BamlValueMedia::clear_mime_type() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.mime_type_.ClearToEmpty();
  _impl_._has_bits_[0] &= ~0x00000001u;
}
inline const ::std::string& BamlValueMedia::mime_type() const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_mime_type();
}
template <typename Arg_, typename... Args_>
PROTOBUF_ALWAYS_INLINE void BamlValueMedia::set_mime_type(Arg_&& arg, Args_... args) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_._has_bits_[0] |= 0x00000001u;
  _impl_.mime_type_.Set(static_cast<Arg_&&>(arg), args..., GetArena());
}
inline ::std::string* PROTOBUF_NONNULL BamlValueMedia::mutable_mime_type()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::std::string* _s = _internal_mutable_mime_type();
  return _s;
}
inline const ::std::string& BamlValueMedia::_internal_mime_type() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return _impl_.mime_type_.Get();
}
inline void BamlValueMedia::_internal_set_mime_type(const ::std::string& value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_._has_bits_[0] |= 0x00000001u;
  _impl_.mime_type_.Set(value, GetArena());
}
inline ::std::string* PROTOBUF_NONNULL BamlValueMedia::_internal_mutable_mime_type() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_._has_bits_[0] |= 0x00000001u;
  return _impl_.mime_type_.Mutable( GetArena());
}
inline ::std::string* PROTOBUF_NULLABLE BamlValueMedia::release_mime_type() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if ((_impl_._has_bits_[0] & 0x00000001u) == 0) {
    return nullptr;
  }
  _impl_._has_bits_[0] &= ~0x00000001u;
  auto* released = _impl_.mime_type_.Release();
  if (::google::protobuf::internal::DebugHardenForceCopyDefaultString()) {
    _impl_.mime_type_.Set("", GetArena());
  }
  return released;
}
inline void BamlValueMedia::set_allocated_mime_type(::std::string* PROTOBUF_NULLABLE value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value != nullptr) {
    _impl_._has_bits_[0] |= 0x00000001u;
  } else {
    _impl_._has_bits_[0] &= ~0x00000001u;
  }
  _impl_.mime_type_.SetAllocated(value, GetArena());
  if (::google::protobuf::internal::DebugHardenForceCopyDefaultString() && _impl_.mime_type_.IsDefault()) {
    _impl_.mime_type_.Set("", GetArena());
  }
}

inline bool BamlValueMedia::has_url() const {
  return value_case() == kUrl;
}
inline void BamlValueMedia::set_has_url() {
  _impl_._oneof_case_[0] = kUrl;
}
inline void BamlValueMedia::clear_url() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value_case() == kUrl) {
    _impl_.value_.url_.Destroy();
    clear_has_value();
  }
}
inline const ::std::string& BamlValueMedia::url() const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_url();
}
template <typename Arg_, typename... Args_>
PROTOBUF_ALWAYS_INLINE void BamlValueMedia::set_url(Arg_&& arg, Args_... args) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value_case() != kUrl) {
    clear_value();

    set_has_url();
    _impl_.value_.url_.InitDefault();
  }
  _impl_.value_.url_.Set(static_cast<Arg_&&>(arg), args..., GetArena());
}
inline ::std::string* PROTOBUF_NONNULL BamlValueMedia::mutable_url()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::std::string* _s = _internal_mutable_url();
  return _s;
}
inline const ::std::string& BamlValueMedia::_internal_url() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  if (value_case() != kUrl) {
    return ::google::protobuf::internal::GetEmptyStringAlreadyInited();
  }
  return _impl_.value_.url_.Get();
}
inline void BamlValueMedia::_internal_set_url(const ::std::string& value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value_case() != kUrl) {
    clear_value();

    set_has_url();
    _impl_.value_.url_.InitDefault();
  }
  _impl_.value_.url_.Set(value, GetArena());
}
inline ::std::string* PROTOBUF_NONNULL BamlValueMedia::_internal_mutable_url() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value_case() != kUrl) {
    clear_value();

    set_has_url();
    _impl_.value_.url_.InitDefault();
  }
  return _impl_.value_.url_.Mutable( GetArena());
}
inline ::std::string* PROTOBUF_NULLABLE BamlValueMedia::release_url() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value_case() != kUrl) {
    return nullptr;
  }
  clear_has_value();
  return _impl_.value_.url_.Release();
}
inline void BamlValueMedia::set_allocated_url(::std::string* PROTOBUF_NULLABLE value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (has_value()) {
    clear_value();
  }
  if (value != nullptr) {
    set_has_url();
    _impl_.value_.url_.InitAllocated(value, GetArena());
  }
}

inline bool BamlValueMedia::has_base64() const {
  return value_case() == kBase64;
}
inline void BamlValueMedia::set_has_base64() {
  _impl_._oneof_case_[0] = kBase64;
}
inline void BamlValueMedia::clear_base64() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value_case() == kBase64) {
    _impl_.value_.base64_.Destroy();
    clear_has_value();
  }
}
inline const ::std::string& BamlValueMedia::base64() const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_base64();
}
template <typename Arg_, typename... Args_>
PROTOBUF_ALWAYS_INLINE void BamlValueMedia::set_base64(Arg_&& arg, Args_... args) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value_case() != kBase64) {
    clear_value();

    set_has_base64();
    _impl_.value_.base64_.InitDefault();
  }
  _impl_.value_.base64_.Set(static_cast<Arg_&&>(arg), args..., GetArena());
}
inline ::std::string* PROTOBUF_NONNULL BamlValueMedia::mutable_base64()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::std::string* _s = _internal_mutable_base64();
  return _s;
}
inline const ::std::string& BamlValueMedia::_internal_base64() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  if (value_case() != kBase64) {
    return ::google::protobuf::internal::GetEmptyStringAlreadyInited();
  }
  return _impl_.value_.base64_.Get();
}
inline void BamlValueMedia::_internal_set_base64(const ::std::string& value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value_case() != kBase64) {
    clear_value();

    set_has_base64();
    _impl_.value_.base64_.InitDefault();
  }
  _impl_.value_.base64_.Set(value, GetArena());
}
inline ::std::string* PROTOBUF_NONNULL BamlValueMedia::_internal_mutable_base64() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value_case() != kBase64) {
    clear_value();

    set_has_base64();
    _impl_.value_.base64_.InitDefault();
  }
  return _impl_.value_.base64_.Mutable( GetArena());
}
inline ::std::string* PROTOBUF_NULLABLE BamlValueMedia::release_base64() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value_case() != kBase64) {
    return nullptr;
  }
  clear_has_value();
  return _impl_.value_.base64_.Release();
}
inline void BamlValueMedia::set_allocated_base64(::std::string* PROTOBUF_NULLABLE value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (has_value()) {
    clear_value();
  }
  if (value != nullptr) {
    set_has_base64();
    _impl_.value_.base64_.InitAllocated(value, GetArena());
  }
}

inline bool BamlValueMedia::has_file_content() const {
  return value_case() == kFileContent;
}
inline bool BamlValueMedia::_internal_has_file_content() const {
  return value_case() == kFileContent;
}
inline void BamlValueMedia::set_has_file_content() {
  _impl_._oneof_case_[0] = kFileContent;
}
inline void BamlValueMedia::clear_file_content() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value_case() == kFileContent) {
    if (GetArena() == nullptr) {
      delete _impl_.value_.file_content_;
    } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
      if (_impl_.value_.file_content_ != nullptr) {
        _impl_.value_.file_content_->Clear();
      }
    }
    clear_has_value();
  }
}
inline ::baml_bridge::cffi::v1::BamlValueMediaFileContent* PROTOBUF_NULLABLE BamlValueMedia::release_file_content() {
  if (value_case() == kFileContent) {
    clear_has_value();
    auto* temp = _impl_.value_.file_content_;
    if (GetArena() != nullptr) {
      temp = ::google::protobuf::internal::DuplicateIfNonNull(temp);
    }
    _impl_.value_.file_content_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline const ::baml_bridge::cffi::v1::BamlValueMediaFileContent& BamlValueMedia::_internal_file_content() const {
  return value_case() == kFileContent ? *_impl_.value_.file_content_ : reinterpret_cast<::baml_bridge::cffi::v1::BamlValueMediaFileContent&>(::baml_bridge::cffi::v1::_BamlValueMediaFileContent_default_instance_);
}
inline const ::baml_bridge::cffi::v1::BamlValueMediaFileContent& BamlValueMedia::file_content() const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_file_content();
}
inline ::baml_bridge::cffi::v1::BamlValueMediaFileContent* PROTOBUF_NULLABLE BamlValueMedia::unsafe_arena_release_file_content() {
  if (value_case() == kFileContent) {
    clear_has_value();
    auto* temp = _impl_.value_.file_content_;
    _impl_.value_.file_content_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline void BamlValueMedia::unsafe_arena_set_allocated_file_content(
    ::baml_bridge::cffi::v1::BamlValueMediaFileContent* PROTOBUF_NULLABLE value) {
  clear_value();
  if (value) {
    set_has_file_content();
    _impl_.value_.file_content_ = value;
  }
}
inline ::baml_bridge::cffi::v1::BamlValueMediaFileContent* PROTOBUF_NONNULL BamlValueMedia::_internal_mutable_file_content() {
  if (value_case() != kFileContent) {
    clear_value();
    set_has_file_content();
    _impl_.value_.file_content_ =
        ::google::protobuf::MessageLite::DefaultConstruct<::baml_bridge::cffi::v1::BamlValueMediaFileContent>(GetArena());
  }
  return _impl_.value_.file_content_;
}
inline ::baml_bridge::cffi::v1::BamlValueMediaFileContent* PROTOBUF_NONNULL BamlValueMedia::mutable_file_content()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::baml_bridge::cffi::v1::BamlValueMediaFileContent* _msg = _internal_mutable_file_content();
  return _msg;
}

inline bool BamlValueMedia::has_value() const {
  return value_case() != VALUE_NOT_SET;
}
inline void BamlValueMedia::clear_has_value() {
  _impl_._oneof_case_[0] = VALUE_NOT_SET;
}
inline BamlValueMedia::ValueCase BamlValueMedia::value_case() const {
  return BamlValueMedia::ValueCase(_impl_._oneof_case_[0]);
}

inline void BamlValueMediaFileContent::clear_name() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.name_.ClearToEmpty();
  _impl_._has_bits_[0] &= ~0x00000001u;
}
inline const ::std::string& BamlValueMediaFileContent::name() const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_name();
}
template <typename Arg_, typename... Args_>
PROTOBUF_ALWAYS_INLINE void BamlValueMediaFileContent::set_name(Arg_&& arg, Args_... args) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_._has_bits_[0] |= 0x00000001u;
  _impl_.name_.Set(static_cast<Arg_&&>(arg), args..., GetArena());
}
inline ::std::string* PROTOBUF_NONNULL BamlValueMediaFileContent::mutable_name()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::std::string* _s = _internal_mutable_name();
  return _s;
}
inline const ::std::string& BamlValueMediaFileContent::_internal_name() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return _impl_.name_.Get();
}
inline void BamlValueMediaFileContent::_internal_set_name(const ::std::string& value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_._has_bits_[0] |= 0x00000001u;
  _impl_.name_.Set(value, GetArena());
}
inline ::std::string* PROTOBUF_NONNULL BamlValueMediaFileContent::_internal_mutable_name() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_._has_bits_[0] |= 0x00000001u;
  return _impl_.name_.Mutable( GetArena());
}
inline ::std::string* PROTOBUF_NULLABLE BamlValueMediaFileContent::release_name() {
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
inline void BamlValueMediaFileContent::set_allocated_name(::std::string* PROTOBUF_NULLABLE value) {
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

inline void BamlValueMediaFileContent::clear_base64() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.base64_.ClearToEmpty();
  _impl_._has_bits_[0] &= ~0x00000002u;
}
inline const ::std::string& BamlValueMediaFileContent::base64() const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_base64();
}
template <typename Arg_, typename... Args_>
PROTOBUF_ALWAYS_INLINE void BamlValueMediaFileContent::set_base64(Arg_&& arg, Args_... args) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_._has_bits_[0] |= 0x00000002u;
  _impl_.base64_.Set(static_cast<Arg_&&>(arg), args..., GetArena());
}
inline ::std::string* PROTOBUF_NONNULL BamlValueMediaFileContent::mutable_base64()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::std::string* _s = _internal_mutable_base64();
  return _s;
}
inline const ::std::string& BamlValueMediaFileContent::_internal_base64() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return _impl_.base64_.Get();
}
inline void BamlValueMediaFileContent::_internal_set_base64(const ::std::string& value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_._has_bits_[0] |= 0x00000002u;
  _impl_.base64_.Set(value, GetArena());
}
inline ::std::string* PROTOBUF_NONNULL BamlValueMediaFileContent::_internal_mutable_base64() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_._has_bits_[0] |= 0x00000002u;
  return _impl_.base64_.Mutable( GetArena());
}
inline ::std::string* PROTOBUF_NULLABLE BamlValueMediaFileContent::release_base64() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if ((_impl_._has_bits_[0] & 0x00000002u) == 0) {
    return nullptr;
  }
  _impl_._has_bits_[0] &= ~0x00000002u;
  auto* released = _impl_.base64_.Release();
  if (::google::protobuf::internal::DebugHardenForceCopyDefaultString()) {
    _impl_.base64_.Set("", GetArena());
  }
  return released;
}
inline void BamlValueMediaFileContent::set_allocated_base64(::std::string* PROTOBUF_NULLABLE value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value != nullptr) {
    _impl_._has_bits_[0] |= 0x00000002u;
  } else {
    _impl_._has_bits_[0] &= ~0x00000002u;
  }
  _impl_.base64_.SetAllocated(value, GetArena());
  if (::google::protobuf::internal::DebugHardenForceCopyDefaultString() && _impl_.base64_.IsDefault()) {
    _impl_.base64_.Set("", GetArena());
  }
}

inline bool BamlValuePromptAst::has_simple() const {
  return value_case() == kSimple;
}
inline bool BamlValuePromptAst::_internal_has_simple() const {
  return value_case() == kSimple;
}
inline void BamlValuePromptAst::set_has_simple() {
  _impl_._oneof_case_[0] = kSimple;
}
inline void BamlValuePromptAst::clear_simple() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value_case() == kSimple) {
    if (GetArena() == nullptr) {
      delete _impl_.value_.simple_;
    } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
      if (_impl_.value_.simple_ != nullptr) {
        _impl_.value_.simple_->Clear();
      }
    }
    clear_has_value();
  }
}
inline ::baml_bridge::cffi::v1::BamlValuePromptAstSimple* PROTOBUF_NULLABLE BamlValuePromptAst::release_simple() {
  if (value_case() == kSimple) {
    clear_has_value();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::BamlValuePromptAstSimple*>(_impl_.value_.simple_);
    if (GetArena() != nullptr) {
      temp = ::google::protobuf::internal::DuplicateIfNonNull(temp);
    }
    _impl_.value_.simple_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline const ::baml_bridge::cffi::v1::BamlValuePromptAstSimple& BamlValuePromptAst::_internal_simple() const {
  return value_case() == kSimple ? *reinterpret_cast<::baml_bridge::cffi::v1::BamlValuePromptAstSimple*>(_impl_.value_.simple_) : reinterpret_cast<::baml_bridge::cffi::v1::BamlValuePromptAstSimple&>(::baml_bridge::cffi::v1::_BamlValuePromptAstSimple_default_instance_);
}
inline const ::baml_bridge::cffi::v1::BamlValuePromptAstSimple& BamlValuePromptAst::simple() const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_simple();
}
inline ::baml_bridge::cffi::v1::BamlValuePromptAstSimple* PROTOBUF_NULLABLE BamlValuePromptAst::unsafe_arena_release_simple() {
  if (value_case() == kSimple) {
    clear_has_value();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::BamlValuePromptAstSimple*>(_impl_.value_.simple_);
    _impl_.value_.simple_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline void BamlValuePromptAst::unsafe_arena_set_allocated_simple(
    ::baml_bridge::cffi::v1::BamlValuePromptAstSimple* PROTOBUF_NULLABLE value) {
  clear_value();
  if (value) {
    set_has_simple();
    _impl_.value_.simple_ = reinterpret_cast<::google::protobuf::MessageLite*>(value);
  }
}
inline ::baml_bridge::cffi::v1::BamlValuePromptAstSimple* PROTOBUF_NONNULL BamlValuePromptAst::_internal_mutable_simple() {
  if (value_case() != kSimple) {
    clear_value();
    set_has_simple();
    _impl_.value_.simple_ = reinterpret_cast<::google::protobuf::MessageLite*>(
        ::google::protobuf::MessageLite::DefaultConstruct<::baml_bridge::cffi::v1::BamlValuePromptAstSimple>(GetArena()));
  }
  return reinterpret_cast<::baml_bridge::cffi::v1::BamlValuePromptAstSimple*>(_impl_.value_.simple_);
}
inline ::baml_bridge::cffi::v1::BamlValuePromptAstSimple* PROTOBUF_NONNULL BamlValuePromptAst::mutable_simple()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::baml_bridge::cffi::v1::BamlValuePromptAstSimple* _msg = _internal_mutable_simple();
  return _msg;
}

inline bool BamlValuePromptAst::has_message() const {
  return value_case() == kMessage;
}
inline bool BamlValuePromptAst::_internal_has_message() const {
  return value_case() == kMessage;
}
inline void BamlValuePromptAst::set_has_message() {
  _impl_._oneof_case_[0] = kMessage;
}
inline void BamlValuePromptAst::clear_message() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value_case() == kMessage) {
    if (GetArena() == nullptr) {
      delete _impl_.value_.message_;
    } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
      if (_impl_.value_.message_ != nullptr) {
        _impl_.value_.message_->Clear();
      }
    }
    clear_has_value();
  }
}
inline ::baml_bridge::cffi::v1::BamlValuePromptAstMessage* PROTOBUF_NULLABLE BamlValuePromptAst::release_message() {
  if (value_case() == kMessage) {
    clear_has_value();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::BamlValuePromptAstMessage*>(_impl_.value_.message_);
    if (GetArena() != nullptr) {
      temp = ::google::protobuf::internal::DuplicateIfNonNull(temp);
    }
    _impl_.value_.message_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline const ::baml_bridge::cffi::v1::BamlValuePromptAstMessage& BamlValuePromptAst::_internal_message() const {
  return value_case() == kMessage ? *reinterpret_cast<::baml_bridge::cffi::v1::BamlValuePromptAstMessage*>(_impl_.value_.message_) : reinterpret_cast<::baml_bridge::cffi::v1::BamlValuePromptAstMessage&>(::baml_bridge::cffi::v1::_BamlValuePromptAstMessage_default_instance_);
}
inline const ::baml_bridge::cffi::v1::BamlValuePromptAstMessage& BamlValuePromptAst::message() const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_message();
}
inline ::baml_bridge::cffi::v1::BamlValuePromptAstMessage* PROTOBUF_NULLABLE BamlValuePromptAst::unsafe_arena_release_message() {
  if (value_case() == kMessage) {
    clear_has_value();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::BamlValuePromptAstMessage*>(_impl_.value_.message_);
    _impl_.value_.message_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline void BamlValuePromptAst::unsafe_arena_set_allocated_message(
    ::baml_bridge::cffi::v1::BamlValuePromptAstMessage* PROTOBUF_NULLABLE value) {
  clear_value();
  if (value) {
    set_has_message();
    _impl_.value_.message_ = reinterpret_cast<::google::protobuf::MessageLite*>(value);
  }
}
inline ::baml_bridge::cffi::v1::BamlValuePromptAstMessage* PROTOBUF_NONNULL BamlValuePromptAst::_internal_mutable_message() {
  if (value_case() != kMessage) {
    clear_value();
    set_has_message();
    _impl_.value_.message_ = reinterpret_cast<::google::protobuf::MessageLite*>(
        ::google::protobuf::MessageLite::DefaultConstruct<::baml_bridge::cffi::v1::BamlValuePromptAstMessage>(GetArena()));
  }
  return reinterpret_cast<::baml_bridge::cffi::v1::BamlValuePromptAstMessage*>(_impl_.value_.message_);
}
inline ::baml_bridge::cffi::v1::BamlValuePromptAstMessage* PROTOBUF_NONNULL BamlValuePromptAst::mutable_message()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::baml_bridge::cffi::v1::BamlValuePromptAstMessage* _msg = _internal_mutable_message();
  return _msg;
}

inline bool BamlValuePromptAst::has_multiple() const {
  return value_case() == kMultiple;
}
inline bool BamlValuePromptAst::_internal_has_multiple() const {
  return value_case() == kMultiple;
}
inline void BamlValuePromptAst::set_has_multiple() {
  _impl_._oneof_case_[0] = kMultiple;
}
inline void BamlValuePromptAst::clear_multiple() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value_case() == kMultiple) {
    if (GetArena() == nullptr) {
      delete _impl_.value_.multiple_;
    } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
      if (_impl_.value_.multiple_ != nullptr) {
        _impl_.value_.multiple_->Clear();
      }
    }
    clear_has_value();
  }
}
inline ::baml_bridge::cffi::v1::BamlValuePromptAstMultiple* PROTOBUF_NULLABLE BamlValuePromptAst::release_multiple() {
  if (value_case() == kMultiple) {
    clear_has_value();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::BamlValuePromptAstMultiple*>(_impl_.value_.multiple_);
    if (GetArena() != nullptr) {
      temp = ::google::protobuf::internal::DuplicateIfNonNull(temp);
    }
    _impl_.value_.multiple_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline const ::baml_bridge::cffi::v1::BamlValuePromptAstMultiple& BamlValuePromptAst::_internal_multiple() const {
  return value_case() == kMultiple ? *reinterpret_cast<::baml_bridge::cffi::v1::BamlValuePromptAstMultiple*>(_impl_.value_.multiple_) : reinterpret_cast<::baml_bridge::cffi::v1::BamlValuePromptAstMultiple&>(::baml_bridge::cffi::v1::_BamlValuePromptAstMultiple_default_instance_);
}
inline const ::baml_bridge::cffi::v1::BamlValuePromptAstMultiple& BamlValuePromptAst::multiple() const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_multiple();
}
inline ::baml_bridge::cffi::v1::BamlValuePromptAstMultiple* PROTOBUF_NULLABLE BamlValuePromptAst::unsafe_arena_release_multiple() {
  if (value_case() == kMultiple) {
    clear_has_value();
    auto* temp = reinterpret_cast<::baml_bridge::cffi::v1::BamlValuePromptAstMultiple*>(_impl_.value_.multiple_);
    _impl_.value_.multiple_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline void BamlValuePromptAst::unsafe_arena_set_allocated_multiple(
    ::baml_bridge::cffi::v1::BamlValuePromptAstMultiple* PROTOBUF_NULLABLE value) {
  clear_value();
  if (value) {
    set_has_multiple();
    _impl_.value_.multiple_ = reinterpret_cast<::google::protobuf::MessageLite*>(value);
  }
}
inline ::baml_bridge::cffi::v1::BamlValuePromptAstMultiple* PROTOBUF_NONNULL BamlValuePromptAst::_internal_mutable_multiple() {
  if (value_case() != kMultiple) {
    clear_value();
    set_has_multiple();
    _impl_.value_.multiple_ = reinterpret_cast<::google::protobuf::MessageLite*>(
        ::google::protobuf::MessageLite::DefaultConstruct<::baml_bridge::cffi::v1::BamlValuePromptAstMultiple>(GetArena()));
  }
  return reinterpret_cast<::baml_bridge::cffi::v1::BamlValuePromptAstMultiple*>(_impl_.value_.multiple_);
}
inline ::baml_bridge::cffi::v1::BamlValuePromptAstMultiple* PROTOBUF_NONNULL BamlValuePromptAst::mutable_multiple()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::baml_bridge::cffi::v1::BamlValuePromptAstMultiple* _msg = _internal_mutable_multiple();
  return _msg;
}

inline bool BamlValuePromptAst::has_value() const {
  return value_case() != VALUE_NOT_SET;
}
inline void BamlValuePromptAst::clear_has_value() {
  _impl_._oneof_case_[0] = VALUE_NOT_SET;
}
inline BamlValuePromptAst::ValueCase BamlValuePromptAst::value_case() const {
  return BamlValuePromptAst::ValueCase(_impl_._oneof_case_[0]);
}

inline void BamlValuePromptAstMessage::clear_role() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.role_.ClearToEmpty();
  _impl_._has_bits_[0] &= ~0x00000001u;
}
inline const ::std::string& BamlValuePromptAstMessage::role() const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_role();
}
template <typename Arg_, typename... Args_>
PROTOBUF_ALWAYS_INLINE void BamlValuePromptAstMessage::set_role(Arg_&& arg, Args_... args) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_._has_bits_[0] |= 0x00000001u;
  _impl_.role_.Set(static_cast<Arg_&&>(arg), args..., GetArena());
}
inline ::std::string* PROTOBUF_NONNULL BamlValuePromptAstMessage::mutable_role()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::std::string* _s = _internal_mutable_role();
  return _s;
}
inline const ::std::string& BamlValuePromptAstMessage::_internal_role() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return _impl_.role_.Get();
}
inline void BamlValuePromptAstMessage::_internal_set_role(const ::std::string& value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_._has_bits_[0] |= 0x00000001u;
  _impl_.role_.Set(value, GetArena());
}
inline ::std::string* PROTOBUF_NONNULL BamlValuePromptAstMessage::_internal_mutable_role() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_._has_bits_[0] |= 0x00000001u;
  return _impl_.role_.Mutable( GetArena());
}
inline ::std::string* PROTOBUF_NULLABLE BamlValuePromptAstMessage::release_role() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if ((_impl_._has_bits_[0] & 0x00000001u) == 0) {
    return nullptr;
  }
  _impl_._has_bits_[0] &= ~0x00000001u;
  auto* released = _impl_.role_.Release();
  if (::google::protobuf::internal::DebugHardenForceCopyDefaultString()) {
    _impl_.role_.Set("", GetArena());
  }
  return released;
}
inline void BamlValuePromptAstMessage::set_allocated_role(::std::string* PROTOBUF_NULLABLE value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value != nullptr) {
    _impl_._has_bits_[0] |= 0x00000001u;
  } else {
    _impl_._has_bits_[0] &= ~0x00000001u;
  }
  _impl_.role_.SetAllocated(value, GetArena());
  if (::google::protobuf::internal::DebugHardenForceCopyDefaultString() && _impl_.role_.IsDefault()) {
    _impl_.role_.Set("", GetArena());
  }
}

inline bool BamlValuePromptAstMessage::has_content() const {
  bool value = (_impl_._has_bits_[0] & 0x00000004u) != 0;
  PROTOBUF_ASSUME(!value || _impl_.content_ != nullptr);
  return value;
}
inline void BamlValuePromptAstMessage::clear_content() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (_impl_.content_ != nullptr) _impl_.content_->Clear();
  _impl_._has_bits_[0] &= ~0x00000004u;
}
inline const ::baml_bridge::cffi::v1::BamlValuePromptAstSimple& BamlValuePromptAstMessage::_internal_content() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  const ::baml_bridge::cffi::v1::BamlValuePromptAstSimple* p = _impl_.content_;
  return p != nullptr ? *p : reinterpret_cast<const ::baml_bridge::cffi::v1::BamlValuePromptAstSimple&>(::baml_bridge::cffi::v1::_BamlValuePromptAstSimple_default_instance_);
}
inline const ::baml_bridge::cffi::v1::BamlValuePromptAstSimple& BamlValuePromptAstMessage::content() const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_content();
}
inline void BamlValuePromptAstMessage::unsafe_arena_set_allocated_content(
    ::baml_bridge::cffi::v1::BamlValuePromptAstSimple* PROTOBUF_NULLABLE value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (GetArena() == nullptr) {
    delete reinterpret_cast<::google::protobuf::MessageLite*>(_impl_.content_);
  }
  _impl_.content_ = reinterpret_cast<::baml_bridge::cffi::v1::BamlValuePromptAstSimple*>(value);
  if (value != nullptr) {
    _impl_._has_bits_[0] |= 0x00000004u;
  } else {
    _impl_._has_bits_[0] &= ~0x00000004u;
  }
}
inline ::baml_bridge::cffi::v1::BamlValuePromptAstSimple* PROTOBUF_NULLABLE BamlValuePromptAstMessage::release_content() {
  ::google::protobuf::internal::TSanWrite(&_impl_);

  _impl_._has_bits_[0] &= ~0x00000004u;
  ::baml_bridge::cffi::v1::BamlValuePromptAstSimple* released = _impl_.content_;
  _impl_.content_ = nullptr;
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
inline ::baml_bridge::cffi::v1::BamlValuePromptAstSimple* PROTOBUF_NULLABLE BamlValuePromptAstMessage::unsafe_arena_release_content() {
  ::google::protobuf::internal::TSanWrite(&_impl_);

  _impl_._has_bits_[0] &= ~0x00000004u;
  ::baml_bridge::cffi::v1::BamlValuePromptAstSimple* temp = _impl_.content_;
  _impl_.content_ = nullptr;
  return temp;
}
inline ::baml_bridge::cffi::v1::BamlValuePromptAstSimple* PROTOBUF_NONNULL BamlValuePromptAstMessage::_internal_mutable_content() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (_impl_.content_ == nullptr) {
    auto* p = ::google::protobuf::MessageLite::DefaultConstruct<::baml_bridge::cffi::v1::BamlValuePromptAstSimple>(GetArena());
    _impl_.content_ = reinterpret_cast<::baml_bridge::cffi::v1::BamlValuePromptAstSimple*>(p);
  }
  return _impl_.content_;
}
inline ::baml_bridge::cffi::v1::BamlValuePromptAstSimple* PROTOBUF_NONNULL BamlValuePromptAstMessage::mutable_content()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  _impl_._has_bits_[0] |= 0x00000004u;
  ::baml_bridge::cffi::v1::BamlValuePromptAstSimple* _msg = _internal_mutable_content();
  return _msg;
}
inline void BamlValuePromptAstMessage::set_allocated_content(::baml_bridge::cffi::v1::BamlValuePromptAstSimple* PROTOBUF_NULLABLE value) {
  ::google::protobuf::Arena* message_arena = GetArena();
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (message_arena == nullptr) {
    delete reinterpret_cast<::google::protobuf::MessageLite*>(_impl_.content_);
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

  _impl_.content_ = reinterpret_cast<::baml_bridge::cffi::v1::BamlValuePromptAstSimple*>(value);
}

inline void BamlValuePromptAstMessage::clear_metadata_as_json() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.metadata_as_json_.ClearToEmpty();
  _impl_._has_bits_[0] &= ~0x00000002u;
}
inline const ::std::string& BamlValuePromptAstMessage::metadata_as_json() const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_metadata_as_json();
}
template <typename Arg_, typename... Args_>
PROTOBUF_ALWAYS_INLINE void BamlValuePromptAstMessage::set_metadata_as_json(Arg_&& arg, Args_... args) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_._has_bits_[0] |= 0x00000002u;
  _impl_.metadata_as_json_.Set(static_cast<Arg_&&>(arg), args..., GetArena());
}
inline ::std::string* PROTOBUF_NONNULL BamlValuePromptAstMessage::mutable_metadata_as_json()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::std::string* _s = _internal_mutable_metadata_as_json();
  return _s;
}
inline const ::std::string& BamlValuePromptAstMessage::_internal_metadata_as_json() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return _impl_.metadata_as_json_.Get();
}
inline void BamlValuePromptAstMessage::_internal_set_metadata_as_json(const ::std::string& value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_._has_bits_[0] |= 0x00000002u;
  _impl_.metadata_as_json_.Set(value, GetArena());
}
inline ::std::string* PROTOBUF_NONNULL BamlValuePromptAstMessage::_internal_mutable_metadata_as_json() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_._has_bits_[0] |= 0x00000002u;
  return _impl_.metadata_as_json_.Mutable( GetArena());
}
inline ::std::string* PROTOBUF_NULLABLE BamlValuePromptAstMessage::release_metadata_as_json() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if ((_impl_._has_bits_[0] & 0x00000002u) == 0) {
    return nullptr;
  }
  _impl_._has_bits_[0] &= ~0x00000002u;
  auto* released = _impl_.metadata_as_json_.Release();
  if (::google::protobuf::internal::DebugHardenForceCopyDefaultString()) {
    _impl_.metadata_as_json_.Set("", GetArena());
  }
  return released;
}
inline void BamlValuePromptAstMessage::set_allocated_metadata_as_json(::std::string* PROTOBUF_NULLABLE value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value != nullptr) {
    _impl_._has_bits_[0] |= 0x00000002u;
  } else {
    _impl_._has_bits_[0] &= ~0x00000002u;
  }
  _impl_.metadata_as_json_.SetAllocated(value, GetArena());
  if (::google::protobuf::internal::DebugHardenForceCopyDefaultString() && _impl_.metadata_as_json_.IsDefault()) {
    _impl_.metadata_as_json_.Set("", GetArena());
  }
}

inline int BamlValuePromptAstMultiple::_internal_items_size() const {
  return _internal_items().size();
}
inline int BamlValuePromptAstMultiple::items_size() const {
  return _internal_items_size();
}
inline void BamlValuePromptAstMultiple::clear_items() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.items_.Clear();
}
inline ::baml_bridge::cffi::v1::BamlValuePromptAst* PROTOBUF_NONNULL BamlValuePromptAstMultiple::mutable_items(int index)
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_mutable_items()->Mutable(index);
}
inline ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlValuePromptAst>* PROTOBUF_NONNULL BamlValuePromptAstMultiple::mutable_items()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  return _internal_mutable_items();
}
inline const ::baml_bridge::cffi::v1::BamlValuePromptAst& BamlValuePromptAstMultiple::items(int index) const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_items().Get(index);
}
inline ::baml_bridge::cffi::v1::BamlValuePromptAst* PROTOBUF_NONNULL BamlValuePromptAstMultiple::add_items()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::baml_bridge::cffi::v1::BamlValuePromptAst* _add = _internal_mutable_items()->Add();
  return _add;
}
inline const ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlValuePromptAst>& BamlValuePromptAstMultiple::items() const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_items();
}
inline const ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlValuePromptAst>&
BamlValuePromptAstMultiple::_internal_items() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return _impl_.items_;
}
inline ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlValuePromptAst>* PROTOBUF_NONNULL
BamlValuePromptAstMultiple::_internal_mutable_items() {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return &_impl_.items_;
}

inline bool BamlValuePromptAstSimple::has_string() const {
  return value_case() == kString;
}
inline void BamlValuePromptAstSimple::set_has_string() {
  _impl_._oneof_case_[0] = kString;
}
inline void BamlValuePromptAstSimple::clear_string() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value_case() == kString) {
    _impl_.value_.string_.Destroy();
    clear_has_value();
  }
}
inline const ::std::string& BamlValuePromptAstSimple::string() const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_string();
}
template <typename Arg_, typename... Args_>
PROTOBUF_ALWAYS_INLINE void BamlValuePromptAstSimple::set_string(Arg_&& arg, Args_... args) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value_case() != kString) {
    clear_value();

    set_has_string();
    _impl_.value_.string_.InitDefault();
  }
  _impl_.value_.string_.Set(static_cast<Arg_&&>(arg), args..., GetArena());
}
inline ::std::string* PROTOBUF_NONNULL BamlValuePromptAstSimple::mutable_string()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::std::string* _s = _internal_mutable_string();
  return _s;
}
inline const ::std::string& BamlValuePromptAstSimple::_internal_string() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  if (value_case() != kString) {
    return ::google::protobuf::internal::GetEmptyStringAlreadyInited();
  }
  return _impl_.value_.string_.Get();
}
inline void BamlValuePromptAstSimple::_internal_set_string(const ::std::string& value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value_case() != kString) {
    clear_value();

    set_has_string();
    _impl_.value_.string_.InitDefault();
  }
  _impl_.value_.string_.Set(value, GetArena());
}
inline ::std::string* PROTOBUF_NONNULL BamlValuePromptAstSimple::_internal_mutable_string() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value_case() != kString) {
    clear_value();

    set_has_string();
    _impl_.value_.string_.InitDefault();
  }
  return _impl_.value_.string_.Mutable( GetArena());
}
inline ::std::string* PROTOBUF_NULLABLE BamlValuePromptAstSimple::release_string() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value_case() != kString) {
    return nullptr;
  }
  clear_has_value();
  return _impl_.value_.string_.Release();
}
inline void BamlValuePromptAstSimple::set_allocated_string(::std::string* PROTOBUF_NULLABLE value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (has_value()) {
    clear_value();
  }
  if (value != nullptr) {
    set_has_string();
    _impl_.value_.string_.InitAllocated(value, GetArena());
  }
}

inline bool BamlValuePromptAstSimple::has_media() const {
  return value_case() == kMedia;
}
inline bool BamlValuePromptAstSimple::_internal_has_media() const {
  return value_case() == kMedia;
}
inline void BamlValuePromptAstSimple::set_has_media() {
  _impl_._oneof_case_[0] = kMedia;
}
inline void BamlValuePromptAstSimple::clear_media() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value_case() == kMedia) {
    if (GetArena() == nullptr) {
      delete _impl_.value_.media_;
    } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
      if (_impl_.value_.media_ != nullptr) {
        _impl_.value_.media_->Clear();
      }
    }
    clear_has_value();
  }
}
inline ::baml_bridge::cffi::v1::BamlValueMedia* PROTOBUF_NULLABLE BamlValuePromptAstSimple::release_media() {
  if (value_case() == kMedia) {
    clear_has_value();
    auto* temp = _impl_.value_.media_;
    if (GetArena() != nullptr) {
      temp = ::google::protobuf::internal::DuplicateIfNonNull(temp);
    }
    _impl_.value_.media_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline const ::baml_bridge::cffi::v1::BamlValueMedia& BamlValuePromptAstSimple::_internal_media() const {
  return value_case() == kMedia ? *_impl_.value_.media_ : reinterpret_cast<::baml_bridge::cffi::v1::BamlValueMedia&>(::baml_bridge::cffi::v1::_BamlValueMedia_default_instance_);
}
inline const ::baml_bridge::cffi::v1::BamlValueMedia& BamlValuePromptAstSimple::media() const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_media();
}
inline ::baml_bridge::cffi::v1::BamlValueMedia* PROTOBUF_NULLABLE BamlValuePromptAstSimple::unsafe_arena_release_media() {
  if (value_case() == kMedia) {
    clear_has_value();
    auto* temp = _impl_.value_.media_;
    _impl_.value_.media_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline void BamlValuePromptAstSimple::unsafe_arena_set_allocated_media(
    ::baml_bridge::cffi::v1::BamlValueMedia* PROTOBUF_NULLABLE value) {
  clear_value();
  if (value) {
    set_has_media();
    _impl_.value_.media_ = value;
  }
}
inline ::baml_bridge::cffi::v1::BamlValueMedia* PROTOBUF_NONNULL BamlValuePromptAstSimple::_internal_mutable_media() {
  if (value_case() != kMedia) {
    clear_value();
    set_has_media();
    _impl_.value_.media_ =
        ::google::protobuf::MessageLite::DefaultConstruct<::baml_bridge::cffi::v1::BamlValueMedia>(GetArena());
  }
  return _impl_.value_.media_;
}
inline ::baml_bridge::cffi::v1::BamlValueMedia* PROTOBUF_NONNULL BamlValuePromptAstSimple::mutable_media()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::baml_bridge::cffi::v1::BamlValueMedia* _msg = _internal_mutable_media();
  return _msg;
}

inline bool BamlValuePromptAstSimple::has_multiple() const {
  return value_case() == kMultiple;
}
inline bool BamlValuePromptAstSimple::_internal_has_multiple() const {
  return value_case() == kMultiple;
}
inline void BamlValuePromptAstSimple::set_has_multiple() {
  _impl_._oneof_case_[0] = kMultiple;
}
inline void BamlValuePromptAstSimple::clear_multiple() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value_case() == kMultiple) {
    if (GetArena() == nullptr) {
      delete _impl_.value_.multiple_;
    } else if (::google::protobuf::internal::DebugHardenClearOneofMessageOnArena()) {
      if (_impl_.value_.multiple_ != nullptr) {
        _impl_.value_.multiple_->Clear();
      }
    }
    clear_has_value();
  }
}
inline ::baml_bridge::cffi::v1::BamlValuePromptAstSimpleMultiple* PROTOBUF_NULLABLE BamlValuePromptAstSimple::release_multiple() {
  if (value_case() == kMultiple) {
    clear_has_value();
    auto* temp = _impl_.value_.multiple_;
    if (GetArena() != nullptr) {
      temp = ::google::protobuf::internal::DuplicateIfNonNull(temp);
    }
    _impl_.value_.multiple_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline const ::baml_bridge::cffi::v1::BamlValuePromptAstSimpleMultiple& BamlValuePromptAstSimple::_internal_multiple() const {
  return value_case() == kMultiple ? *_impl_.value_.multiple_ : reinterpret_cast<::baml_bridge::cffi::v1::BamlValuePromptAstSimpleMultiple&>(::baml_bridge::cffi::v1::_BamlValuePromptAstSimpleMultiple_default_instance_);
}
inline const ::baml_bridge::cffi::v1::BamlValuePromptAstSimpleMultiple& BamlValuePromptAstSimple::multiple() const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_multiple();
}
inline ::baml_bridge::cffi::v1::BamlValuePromptAstSimpleMultiple* PROTOBUF_NULLABLE BamlValuePromptAstSimple::unsafe_arena_release_multiple() {
  if (value_case() == kMultiple) {
    clear_has_value();
    auto* temp = _impl_.value_.multiple_;
    _impl_.value_.multiple_ = nullptr;
    return temp;
  } else {
    return nullptr;
  }
}
inline void BamlValuePromptAstSimple::unsafe_arena_set_allocated_multiple(
    ::baml_bridge::cffi::v1::BamlValuePromptAstSimpleMultiple* PROTOBUF_NULLABLE value) {
  clear_value();
  if (value) {
    set_has_multiple();
    _impl_.value_.multiple_ = value;
  }
}
inline ::baml_bridge::cffi::v1::BamlValuePromptAstSimpleMultiple* PROTOBUF_NONNULL BamlValuePromptAstSimple::_internal_mutable_multiple() {
  if (value_case() != kMultiple) {
    clear_value();
    set_has_multiple();
    _impl_.value_.multiple_ =
        ::google::protobuf::MessageLite::DefaultConstruct<::baml_bridge::cffi::v1::BamlValuePromptAstSimpleMultiple>(GetArena());
  }
  return _impl_.value_.multiple_;
}
inline ::baml_bridge::cffi::v1::BamlValuePromptAstSimpleMultiple* PROTOBUF_NONNULL BamlValuePromptAstSimple::mutable_multiple()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::baml_bridge::cffi::v1::BamlValuePromptAstSimpleMultiple* _msg = _internal_mutable_multiple();
  return _msg;
}

inline bool BamlValuePromptAstSimple::has_value() const {
  return value_case() != VALUE_NOT_SET;
}
inline void BamlValuePromptAstSimple::clear_has_value() {
  _impl_._oneof_case_[0] = VALUE_NOT_SET;
}
inline BamlValuePromptAstSimple::ValueCase BamlValuePromptAstSimple::value_case() const {
  return BamlValuePromptAstSimple::ValueCase(_impl_._oneof_case_[0]);
}

inline int BamlValuePromptAstSimpleMultiple::_internal_items_size() const {
  return _internal_items().size();
}
inline int BamlValuePromptAstSimpleMultiple::items_size() const {
  return _internal_items_size();
}
inline void BamlValuePromptAstSimpleMultiple::clear_items() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.items_.Clear();
}
inline ::baml_bridge::cffi::v1::BamlValuePromptAstSimple* PROTOBUF_NONNULL BamlValuePromptAstSimpleMultiple::mutable_items(int index)
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_mutable_items()->Mutable(index);
}
inline ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlValuePromptAstSimple>* PROTOBUF_NONNULL BamlValuePromptAstSimpleMultiple::mutable_items()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  return _internal_mutable_items();
}
inline const ::baml_bridge::cffi::v1::BamlValuePromptAstSimple& BamlValuePromptAstSimpleMultiple::items(int index) const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_items().Get(index);
}
inline ::baml_bridge::cffi::v1::BamlValuePromptAstSimple* PROTOBUF_NONNULL BamlValuePromptAstSimpleMultiple::add_items()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::baml_bridge::cffi::v1::BamlValuePromptAstSimple* _add = _internal_mutable_items()->Add();
  return _add;
}
inline const ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlValuePromptAstSimple>& BamlValuePromptAstSimpleMultiple::items() const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_items();
}
inline const ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlValuePromptAstSimple>&
BamlValuePromptAstSimpleMultiple::_internal_items() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return _impl_.items_;
}
inline ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlValuePromptAstSimple>* PROTOBUF_NONNULL
BamlValuePromptAstSimpleMultiple::_internal_mutable_items() {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return &_impl_.items_;
}

inline int BamlToHostCall::_internal_args_size() const {
  return _internal_args().size();
}
inline int BamlToHostCall::args_size() const {
  return _internal_args_size();
}
inline void BamlToHostCall::clear_args() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.args_.Clear();
}
inline ::baml_bridge::cffi::v1::BamlToHostArg* PROTOBUF_NONNULL BamlToHostCall::mutable_args(int index)
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_mutable_args()->Mutable(index);
}
inline ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlToHostArg>* PROTOBUF_NONNULL BamlToHostCall::mutable_args()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  return _internal_mutable_args();
}
inline const ::baml_bridge::cffi::v1::BamlToHostArg& BamlToHostCall::args(int index) const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_args().Get(index);
}
inline ::baml_bridge::cffi::v1::BamlToHostArg* PROTOBUF_NONNULL BamlToHostCall::add_args()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::baml_bridge::cffi::v1::BamlToHostArg* _add = _internal_mutable_args()->Add();
  return _add;
}
inline const ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlToHostArg>& BamlToHostCall::args() const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_args();
}
inline const ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlToHostArg>&
BamlToHostCall::_internal_args() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return _impl_.args_;
}
inline ::google::protobuf::RepeatedPtrField<::baml_bridge::cffi::v1::BamlToHostArg>* PROTOBUF_NONNULL
BamlToHostCall::_internal_mutable_args() {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return &_impl_.args_;
}

inline void HostInvocation::clear_host_value_key() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.host_value_key_ = ::uint64_t{0u};
  _impl_._has_bits_[0] &= ~0x00000004u;
}
inline ::uint64_t HostInvocation::host_value_key() const {
  return _internal_host_value_key();
}
inline void HostInvocation::set_host_value_key(::uint64_t value) {
  _internal_set_host_value_key(value);
  _impl_._has_bits_[0] |= 0x00000004u;
}
inline ::uint64_t HostInvocation::_internal_host_value_key() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return _impl_.host_value_key_;
}
inline void HostInvocation::_internal_set_host_value_key(::uint64_t value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.host_value_key_ = value;
}

inline void HostInvocation::clear_callback_id() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.callback_id_ = 0u;
  _impl_._has_bits_[0] &= ~0x00000040u;
}
inline ::uint32_t HostInvocation::callback_id() const {
  return _internal_callback_id();
}
inline void HostInvocation::set_callback_id(::uint32_t value) {
  _internal_set_callback_id(value);
  _impl_._has_bits_[0] |= 0x00000040u;
}
inline ::uint32_t HostInvocation::_internal_callback_id() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return _impl_.callback_id_;
}
inline void HostInvocation::_internal_set_callback_id(::uint32_t value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.callback_id_ = value;
}

inline void HostInvocation::clear_application_args() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.application_args_.ClearToEmpty();
  _impl_._has_bits_[0] &= ~0x00000001u;
}
inline const ::std::string& HostInvocation::application_args() const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_application_args();
}
template <typename Arg_, typename... Args_>
PROTOBUF_ALWAYS_INLINE void HostInvocation::set_application_args(Arg_&& arg, Args_... args) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_._has_bits_[0] |= 0x00000001u;
  _impl_.application_args_.SetBytes(static_cast<Arg_&&>(arg), args..., GetArena());
}
inline ::std::string* PROTOBUF_NONNULL HostInvocation::mutable_application_args()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::std::string* _s = _internal_mutable_application_args();
  return _s;
}
inline const ::std::string& HostInvocation::_internal_application_args() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return _impl_.application_args_.Get();
}
inline void HostInvocation::_internal_set_application_args(const ::std::string& value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_._has_bits_[0] |= 0x00000001u;
  _impl_.application_args_.Set(value, GetArena());
}
inline ::std::string* PROTOBUF_NONNULL HostInvocation::_internal_mutable_application_args() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_._has_bits_[0] |= 0x00000001u;
  return _impl_.application_args_.Mutable( GetArena());
}
inline ::std::string* PROTOBUF_NULLABLE HostInvocation::release_application_args() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if ((_impl_._has_bits_[0] & 0x00000001u) == 0) {
    return nullptr;
  }
  _impl_._has_bits_[0] &= ~0x00000001u;
  auto* released = _impl_.application_args_.Release();
  if (::google::protobuf::internal::DebugHardenForceCopyDefaultString()) {
    _impl_.application_args_.Set("", GetArena());
  }
  return released;
}
inline void HostInvocation::set_allocated_application_args(::std::string* PROTOBUF_NULLABLE value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value != nullptr) {
    _impl_._has_bits_[0] |= 0x00000001u;
  } else {
    _impl_._has_bits_[0] &= ~0x00000001u;
  }
  _impl_.application_args_.SetAllocated(value, GetArena());
  if (::google::protobuf::internal::DebugHardenForceCopyDefaultString() && _impl_.application_args_.IsDefault()) {
    _impl_.application_args_.Set("", GetArena());
  }
}

inline void HostInvocation::clear_effective_state() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.effective_state_ = ::uint64_t{0u};
  _impl_._has_bits_[0] &= ~0x00000008u;
}
inline ::uint64_t HostInvocation::effective_state() const {
  return _internal_effective_state();
}
inline void HostInvocation::set_effective_state(::uint64_t value) {
  _internal_set_effective_state(value);
  _impl_._has_bits_[0] |= 0x00000008u;
}
inline ::uint64_t HostInvocation::_internal_effective_state() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return _impl_.effective_state_;
}
inline void HostInvocation::_internal_set_effective_state(::uint64_t value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.effective_state_ = value;
}

inline void HostInvocation::clear_host_environment() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.host_environment_ = ::uint64_t{0u};
  _impl_._has_bits_[0] &= ~0x00000010u;
}
inline ::uint64_t HostInvocation::host_environment() const {
  return _internal_host_environment();
}
inline void HostInvocation::set_host_environment(::uint64_t value) {
  _internal_set_host_environment(value);
  _impl_._has_bits_[0] |= 0x00000010u;
}
inline ::uint64_t HostInvocation::_internal_host_environment() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return _impl_.host_environment_;
}
inline void HostInvocation::_internal_set_host_environment(::uint64_t value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.host_environment_ = value;
}

inline bool HostInvocation::has_cancel() const {
  bool value = (_impl_._has_bits_[0] & 0x00000002u) != 0;
  PROTOBUF_ASSUME(!value || _impl_.cancel_ != nullptr);
  return value;
}
inline void HostInvocation::clear_cancel() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (_impl_.cancel_ != nullptr) _impl_.cancel_->Clear();
  _impl_._has_bits_[0] &= ~0x00000002u;
}
inline const ::baml_bridge::cffi::v1::BamlOutboundValue& HostInvocation::_internal_cancel() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  const ::baml_bridge::cffi::v1::BamlOutboundValue* p = _impl_.cancel_;
  return p != nullptr ? *p : reinterpret_cast<const ::baml_bridge::cffi::v1::BamlOutboundValue&>(::baml_bridge::cffi::v1::_BamlOutboundValue_default_instance_);
}
inline const ::baml_bridge::cffi::v1::BamlOutboundValue& HostInvocation::cancel() const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_cancel();
}
inline void HostInvocation::unsafe_arena_set_allocated_cancel(
    ::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NULLABLE value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (GetArena() == nullptr) {
    delete reinterpret_cast<::google::protobuf::MessageLite*>(_impl_.cancel_);
  }
  _impl_.cancel_ = reinterpret_cast<::baml_bridge::cffi::v1::BamlOutboundValue*>(value);
  if (value != nullptr) {
    _impl_._has_bits_[0] |= 0x00000002u;
  } else {
    _impl_._has_bits_[0] &= ~0x00000002u;
  }
}
inline ::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NULLABLE HostInvocation::release_cancel() {
  ::google::protobuf::internal::TSanWrite(&_impl_);

  _impl_._has_bits_[0] &= ~0x00000002u;
  ::baml_bridge::cffi::v1::BamlOutboundValue* released = _impl_.cancel_;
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
inline ::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NULLABLE HostInvocation::unsafe_arena_release_cancel() {
  ::google::protobuf::internal::TSanWrite(&_impl_);

  _impl_._has_bits_[0] &= ~0x00000002u;
  ::baml_bridge::cffi::v1::BamlOutboundValue* temp = _impl_.cancel_;
  _impl_.cancel_ = nullptr;
  return temp;
}
inline ::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NONNULL HostInvocation::_internal_mutable_cancel() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (_impl_.cancel_ == nullptr) {
    auto* p = ::google::protobuf::MessageLite::DefaultConstruct<::baml_bridge::cffi::v1::BamlOutboundValue>(GetArena());
    _impl_.cancel_ = reinterpret_cast<::baml_bridge::cffi::v1::BamlOutboundValue*>(p);
  }
  return _impl_.cancel_;
}
inline ::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NONNULL HostInvocation::mutable_cancel()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  _impl_._has_bits_[0] |= 0x00000002u;
  ::baml_bridge::cffi::v1::BamlOutboundValue* _msg = _internal_mutable_cancel();
  return _msg;
}
inline void HostInvocation::set_allocated_cancel(::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NULLABLE value) {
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

  _impl_.cancel_ = reinterpret_cast<::baml_bridge::cffi::v1::BamlOutboundValue*>(value);
}

inline bool HostInvocation::has_deadline_ns() const {
  bool value = (_impl_._has_bits_[0] & 0x00000020u) != 0;
  return value;
}
inline void HostInvocation::clear_deadline_ns() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.deadline_ns_ = ::uint64_t{0u};
  _impl_._has_bits_[0] &= ~0x00000020u;
}
inline ::uint64_t HostInvocation::deadline_ns() const {
  return _internal_deadline_ns();
}
inline void HostInvocation::set_deadline_ns(::uint64_t value) {
  _internal_set_deadline_ns(value);
  _impl_._has_bits_[0] |= 0x00000020u;
}
inline ::uint64_t HostInvocation::_internal_deadline_ns() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return _impl_.deadline_ns_;
}
inline void HostInvocation::_internal_set_deadline_ns(::uint64_t value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.deadline_ns_ = value;
}

inline bool BamlToHostArg::has_value() const {
  bool value = (_impl_._has_bits_[0] & 0x00000002u) != 0;
  PROTOBUF_ASSUME(!value || _impl_.value_ != nullptr);
  return value;
}
inline void BamlToHostArg::clear_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (_impl_.value_ != nullptr) _impl_.value_->Clear();
  _impl_._has_bits_[0] &= ~0x00000002u;
}
inline const ::baml_bridge::cffi::v1::BamlOutboundValue& BamlToHostArg::_internal_value() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  const ::baml_bridge::cffi::v1::BamlOutboundValue* p = _impl_.value_;
  return p != nullptr ? *p : reinterpret_cast<const ::baml_bridge::cffi::v1::BamlOutboundValue&>(::baml_bridge::cffi::v1::_BamlOutboundValue_default_instance_);
}
inline const ::baml_bridge::cffi::v1::BamlOutboundValue& BamlToHostArg::value() const ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_value();
}
inline void BamlToHostArg::unsafe_arena_set_allocated_value(
    ::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NULLABLE value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (GetArena() == nullptr) {
    delete reinterpret_cast<::google::protobuf::MessageLite*>(_impl_.value_);
  }
  _impl_.value_ = reinterpret_cast<::baml_bridge::cffi::v1::BamlOutboundValue*>(value);
  if (value != nullptr) {
    _impl_._has_bits_[0] |= 0x00000002u;
  } else {
    _impl_._has_bits_[0] &= ~0x00000002u;
  }
}
inline ::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NULLABLE BamlToHostArg::release_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);

  _impl_._has_bits_[0] &= ~0x00000002u;
  ::baml_bridge::cffi::v1::BamlOutboundValue* released = _impl_.value_;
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
inline ::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NULLABLE BamlToHostArg::unsafe_arena_release_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);

  _impl_._has_bits_[0] &= ~0x00000002u;
  ::baml_bridge::cffi::v1::BamlOutboundValue* temp = _impl_.value_;
  _impl_.value_ = nullptr;
  return temp;
}
inline ::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NONNULL BamlToHostArg::_internal_mutable_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (_impl_.value_ == nullptr) {
    auto* p = ::google::protobuf::MessageLite::DefaultConstruct<::baml_bridge::cffi::v1::BamlOutboundValue>(GetArena());
    _impl_.value_ = reinterpret_cast<::baml_bridge::cffi::v1::BamlOutboundValue*>(p);
  }
  return _impl_.value_;
}
inline ::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NONNULL BamlToHostArg::mutable_value()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  _impl_._has_bits_[0] |= 0x00000002u;
  ::baml_bridge::cffi::v1::BamlOutboundValue* _msg = _internal_mutable_value();
  return _msg;
}
inline void BamlToHostArg::set_allocated_value(::baml_bridge::cffi::v1::BamlOutboundValue* PROTOBUF_NULLABLE value) {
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

  _impl_.value_ = reinterpret_cast<::baml_bridge::cffi::v1::BamlOutboundValue*>(value);
}

inline void BamlToHostArg::clear_arg_name() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.arg_name_.ClearToEmpty();
  _impl_._has_bits_[0] &= ~0x00000001u;
}
inline const ::std::string& BamlToHostArg::arg_name() const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_arg_name();
}
template <typename Arg_, typename... Args_>
PROTOBUF_ALWAYS_INLINE void BamlToHostArg::set_arg_name(Arg_&& arg, Args_... args) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_._has_bits_[0] |= 0x00000001u;
  _impl_.arg_name_.Set(static_cast<Arg_&&>(arg), args..., GetArena());
}
inline ::std::string* PROTOBUF_NONNULL BamlToHostArg::mutable_arg_name()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::std::string* _s = _internal_mutable_arg_name();
  return _s;
}
inline const ::std::string& BamlToHostArg::_internal_arg_name() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return _impl_.arg_name_.Get();
}
inline void BamlToHostArg::_internal_set_arg_name(const ::std::string& value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_._has_bits_[0] |= 0x00000001u;
  _impl_.arg_name_.Set(value, GetArena());
}
inline ::std::string* PROTOBUF_NONNULL BamlToHostArg::_internal_mutable_arg_name() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_._has_bits_[0] |= 0x00000001u;
  return _impl_.arg_name_.Mutable( GetArena());
}
inline ::std::string* PROTOBUF_NULLABLE BamlToHostArg::release_arg_name() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if ((_impl_._has_bits_[0] & 0x00000001u) == 0) {
    return nullptr;
  }
  _impl_._has_bits_[0] &= ~0x00000001u;
  auto* released = _impl_.arg_name_.Release();
  if (::google::protobuf::internal::DebugHardenForceCopyDefaultString()) {
    _impl_.arg_name_.Set("", GetArena());
  }
  return released;
}
inline void BamlToHostArg::set_allocated_arg_name(::std::string* PROTOBUF_NULLABLE value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (value != nullptr) {
    _impl_._has_bits_[0] |= 0x00000001u;
  } else {
    _impl_._has_bits_[0] &= ~0x00000001u;
  }
  _impl_.arg_name_.SetAllocated(value, GetArena());
  if (::google::protobuf::internal::DebugHardenForceCopyDefaultString() && _impl_.arg_name_.IsDefault()) {
    _impl_.arg_name_.Set("", GetArena());
  }
}

inline void BamlToHostArg::clear_is_optional_arg() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.is_optional_arg_ = false;
  _impl_._has_bits_[0] &= ~0x00000004u;
}
inline bool BamlToHostArg::is_optional_arg() const {
  return _internal_is_optional_arg();
}
inline void BamlToHostArg::set_is_optional_arg(bool value) {
  _internal_set_is_optional_arg(value);
  _impl_._has_bits_[0] |= 0x00000004u;
}
inline bool BamlToHostArg::_internal_is_optional_arg() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return _impl_.is_optional_arg_;
}
inline void BamlToHostArg::_internal_set_is_optional_arg(bool value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.is_optional_arg_ = value;
}

inline bool BamlLiteralValue::has_string_value() const {
  return literal_case() == kStringValue;
}
inline void BamlLiteralValue::set_has_string_value() {
  _impl_._oneof_case_[0] = kStringValue;
}
inline void BamlLiteralValue::clear_string_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (literal_case() == kStringValue) {
    _impl_.literal_.string_value_.Destroy();
    clear_has_literal();
  }
}
inline const ::std::string& BamlLiteralValue::string_value() const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_string_value();
}
template <typename Arg_, typename... Args_>
PROTOBUF_ALWAYS_INLINE void BamlLiteralValue::set_string_value(Arg_&& arg, Args_... args) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (literal_case() != kStringValue) {
    clear_literal();

    set_has_string_value();
    _impl_.literal_.string_value_.InitDefault();
  }
  _impl_.literal_.string_value_.Set(static_cast<Arg_&&>(arg), args..., GetArena());
}
inline ::std::string* PROTOBUF_NONNULL BamlLiteralValue::mutable_string_value()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::std::string* _s = _internal_mutable_string_value();
  return _s;
}
inline const ::std::string& BamlLiteralValue::_internal_string_value() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  if (literal_case() != kStringValue) {
    return ::google::protobuf::internal::GetEmptyStringAlreadyInited();
  }
  return _impl_.literal_.string_value_.Get();
}
inline void BamlLiteralValue::_internal_set_string_value(const ::std::string& value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (literal_case() != kStringValue) {
    clear_literal();

    set_has_string_value();
    _impl_.literal_.string_value_.InitDefault();
  }
  _impl_.literal_.string_value_.Set(value, GetArena());
}
inline ::std::string* PROTOBUF_NONNULL BamlLiteralValue::_internal_mutable_string_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (literal_case() != kStringValue) {
    clear_literal();

    set_has_string_value();
    _impl_.literal_.string_value_.InitDefault();
  }
  return _impl_.literal_.string_value_.Mutable( GetArena());
}
inline ::std::string* PROTOBUF_NULLABLE BamlLiteralValue::release_string_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (literal_case() != kStringValue) {
    return nullptr;
  }
  clear_has_literal();
  return _impl_.literal_.string_value_.Release();
}
inline void BamlLiteralValue::set_allocated_string_value(::std::string* PROTOBUF_NULLABLE value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (has_literal()) {
    clear_literal();
  }
  if (value != nullptr) {
    set_has_string_value();
    _impl_.literal_.string_value_.InitAllocated(value, GetArena());
  }
}

inline bool BamlLiteralValue::has_int_value() const {
  return literal_case() == kIntValue;
}
inline void BamlLiteralValue::set_has_int_value() {
  _impl_._oneof_case_[0] = kIntValue;
}
inline void BamlLiteralValue::clear_int_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (literal_case() == kIntValue) {
    _impl_.literal_.int_value_ = ::int64_t{0};
    clear_has_literal();
  }
}
inline ::int64_t BamlLiteralValue::int_value() const {
  return _internal_int_value();
}
inline void BamlLiteralValue::set_int_value(::int64_t value) {
  if (literal_case() != kIntValue) {
    clear_literal();
    set_has_int_value();
  }
  _impl_.literal_.int_value_ = value;
}
inline ::int64_t BamlLiteralValue::_internal_int_value() const {
  if (literal_case() == kIntValue) {
    return _impl_.literal_.int_value_;
  }
  return ::int64_t{0};
}

inline bool BamlLiteralValue::has_bool_value() const {
  return literal_case() == kBoolValue;
}
inline void BamlLiteralValue::set_has_bool_value() {
  _impl_._oneof_case_[0] = kBoolValue;
}
inline void BamlLiteralValue::clear_bool_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (literal_case() == kBoolValue) {
    _impl_.literal_.bool_value_ = false;
    clear_has_literal();
  }
}
inline bool BamlLiteralValue::bool_value() const {
  return _internal_bool_value();
}
inline void BamlLiteralValue::set_bool_value(bool value) {
  if (literal_case() != kBoolValue) {
    clear_literal();
    set_has_bool_value();
  }
  _impl_.literal_.bool_value_ = value;
}
inline bool BamlLiteralValue::_internal_bool_value() const {
  if (literal_case() == kBoolValue) {
    return _impl_.literal_.bool_value_;
  }
  return false;
}

inline bool BamlLiteralValue::has_bigint_value() const {
  return literal_case() == kBigintValue;
}
inline void BamlLiteralValue::set_has_bigint_value() {
  _impl_._oneof_case_[0] = kBigintValue;
}
inline void BamlLiteralValue::clear_bigint_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (literal_case() == kBigintValue) {
    _impl_.literal_.bigint_value_.Destroy();
    clear_has_literal();
  }
}
inline const ::std::string& BamlLiteralValue::bigint_value() const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_bigint_value();
}
template <typename Arg_, typename... Args_>
PROTOBUF_ALWAYS_INLINE void BamlLiteralValue::set_bigint_value(Arg_&& arg, Args_... args) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (literal_case() != kBigintValue) {
    clear_literal();

    set_has_bigint_value();
    _impl_.literal_.bigint_value_.InitDefault();
  }
  _impl_.literal_.bigint_value_.Set(static_cast<Arg_&&>(arg), args..., GetArena());
}
inline ::std::string* PROTOBUF_NONNULL BamlLiteralValue::mutable_bigint_value()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::std::string* _s = _internal_mutable_bigint_value();
  return _s;
}
inline const ::std::string& BamlLiteralValue::_internal_bigint_value() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  if (literal_case() != kBigintValue) {
    return ::google::protobuf::internal::GetEmptyStringAlreadyInited();
  }
  return _impl_.literal_.bigint_value_.Get();
}
inline void BamlLiteralValue::_internal_set_bigint_value(const ::std::string& value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (literal_case() != kBigintValue) {
    clear_literal();

    set_has_bigint_value();
    _impl_.literal_.bigint_value_.InitDefault();
  }
  _impl_.literal_.bigint_value_.Set(value, GetArena());
}
inline ::std::string* PROTOBUF_NONNULL BamlLiteralValue::_internal_mutable_bigint_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (literal_case() != kBigintValue) {
    clear_literal();

    set_has_bigint_value();
    _impl_.literal_.bigint_value_.InitDefault();
  }
  return _impl_.literal_.bigint_value_.Mutable( GetArena());
}
inline ::std::string* PROTOBUF_NULLABLE BamlLiteralValue::release_bigint_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (literal_case() != kBigintValue) {
    return nullptr;
  }
  clear_has_literal();
  return _impl_.literal_.bigint_value_.Release();
}
inline void BamlLiteralValue::set_allocated_bigint_value(::std::string* PROTOBUF_NULLABLE value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (has_literal()) {
    clear_literal();
  }
  if (value != nullptr) {
    set_has_bigint_value();
    _impl_.literal_.bigint_value_.InitAllocated(value, GetArena());
  }
}

inline bool BamlLiteralValue::has_float_value() const {
  return literal_case() == kFloatValue;
}
inline void BamlLiteralValue::set_has_float_value() {
  _impl_._oneof_case_[0] = kFloatValue;
}
inline void BamlLiteralValue::clear_float_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (literal_case() == kFloatValue) {
    _impl_.literal_.float_value_.Destroy();
    clear_has_literal();
  }
}
inline const ::std::string& BamlLiteralValue::float_value() const
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  return _internal_float_value();
}
template <typename Arg_, typename... Args_>
PROTOBUF_ALWAYS_INLINE void BamlLiteralValue::set_float_value(Arg_&& arg, Args_... args) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (literal_case() != kFloatValue) {
    clear_literal();

    set_has_float_value();
    _impl_.literal_.float_value_.InitDefault();
  }
  _impl_.literal_.float_value_.Set(static_cast<Arg_&&>(arg), args..., GetArena());
}
inline ::std::string* PROTOBUF_NONNULL BamlLiteralValue::mutable_float_value()
    ABSL_ATTRIBUTE_LIFETIME_BOUND {
  ::std::string* _s = _internal_mutable_float_value();
  return _s;
}
inline const ::std::string& BamlLiteralValue::_internal_float_value() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  if (literal_case() != kFloatValue) {
    return ::google::protobuf::internal::GetEmptyStringAlreadyInited();
  }
  return _impl_.literal_.float_value_.Get();
}
inline void BamlLiteralValue::_internal_set_float_value(const ::std::string& value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (literal_case() != kFloatValue) {
    clear_literal();

    set_has_float_value();
    _impl_.literal_.float_value_.InitDefault();
  }
  _impl_.literal_.float_value_.Set(value, GetArena());
}
inline ::std::string* PROTOBUF_NONNULL BamlLiteralValue::_internal_mutable_float_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (literal_case() != kFloatValue) {
    clear_literal();

    set_has_float_value();
    _impl_.literal_.float_value_.InitDefault();
  }
  return _impl_.literal_.float_value_.Mutable( GetArena());
}
inline ::std::string* PROTOBUF_NULLABLE BamlLiteralValue::release_float_value() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (literal_case() != kFloatValue) {
    return nullptr;
  }
  clear_has_literal();
  return _impl_.literal_.float_value_.Release();
}
inline void BamlLiteralValue::set_allocated_float_value(::std::string* PROTOBUF_NULLABLE value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  if (has_literal()) {
    clear_literal();
  }
  if (value != nullptr) {
    set_has_float_value();
    _impl_.literal_.float_value_.InitAllocated(value, GetArena());
  }
}

inline bool BamlLiteralValue::has_literal() const {
  return literal_case() != LITERAL_NOT_SET;
}
inline void BamlLiteralValue::clear_has_literal() {
  _impl_._oneof_case_[0] = LITERAL_NOT_SET;
}
inline BamlLiteralValue::LiteralCase BamlLiteralValue::literal_case() const {
  return BamlLiteralValue::LiteralCase(_impl_._oneof_case_[0]);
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
struct is_proto_enum<::baml_bridge::cffi::v1::MediaTypeEnum> : std::true_type {};

}
}

#include "google/protobuf/port_undef.inc"

#endif
