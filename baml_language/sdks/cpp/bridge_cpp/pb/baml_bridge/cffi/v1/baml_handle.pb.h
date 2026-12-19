#ifndef baml_5fbridge_2fcffi_2fv1_2fbaml_5fhandle_2eproto_2epb_2eh
#define baml_5fbridge_2fcffi_2fv1_2fbaml_5fhandle_2eproto_2epb_2eh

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

#define PROTOBUF_INTERNAL_EXPORT_baml_5fbridge_2fcffi_2fv1_2fbaml_5fhandle_2eproto

namespace google {
namespace protobuf {
namespace internal {
template <typename T>
::absl::string_view GetAnyMessageName();
}
}
}

struct TableStruct_baml_5fbridge_2fcffi_2fv1_2fbaml_5fhandle_2eproto {
  static const ::uint32_t offsets[];
};
namespace baml_bridge {
namespace cffi {
namespace v1 {
enum BamlHandleType : int;
extern const uint32_t BamlHandleType_internal_data_[];
class BamlHandle;
struct BamlHandleDefaultTypeInternal;
extern BamlHandleDefaultTypeInternal _BamlHandle_default_instance_;
extern const ::google::protobuf::internal::ClassDataLite<31> BamlHandle_class_data_;
}
}
}
namespace google {
namespace protobuf {
template <>
internal::EnumTraitsT<::baml_bridge::cffi::v1::BamlHandleType_internal_data_>
    internal::EnumTraitsImpl::value<::baml_bridge::cffi::v1::BamlHandleType>;
}
}

namespace baml_bridge {
namespace cffi {
namespace v1 {
enum BamlHandleType : int {
  HANDLE_UNSPECIFIED = 0,
  UNTAGGED_BEX_HEAP = 2,
  FUNCTION_REF = 5,
  ADT_MEDIA_IMAGE = 6,
  ADT_MEDIA_AUDIO = 7,
  ADT_MEDIA_VIDEO = 8,
  ADT_MEDIA_PDF = 9,
  ADT_PROMPT_AST = 11,
  ADT_TAGGED_HEAP_HANDLE = 14,
  HOST_VALUE_CALLABLE = 15,
  HOST_VALUE_OPAQUE = 16,
  ADT_FUNCTION_SPEC = 17,
  ADT_RUNTIME_VALUE = 18,
  INVOCATION_STATE = 19,
  TRACE_RESERVATION = 20,
  HOST_VALUE_PIN = 21,
  BamlHandleType_INT_MIN_SENTINEL_DO_NOT_USE_ =
      ::std::numeric_limits<::int32_t>::min(),
  BamlHandleType_INT_MAX_SENTINEL_DO_NOT_USE_ =
      ::std::numeric_limits<::int32_t>::max(),
};

extern const uint32_t BamlHandleType_internal_data_[];
inline constexpr BamlHandleType BamlHandleType_MIN =
    static_cast<BamlHandleType>(0);
inline constexpr BamlHandleType BamlHandleType_MAX =
    static_cast<BamlHandleType>(21);
inline bool BamlHandleType_IsValid(int value) {
  return 0 <= value && value <= 21 && ((4180965u >> value) & 1) != 0;
}
inline constexpr int BamlHandleType_ARRAYSIZE = 21 + 1;
const ::std::string& BamlHandleType_Name(BamlHandleType value);
template <typename T>
const ::std::string& BamlHandleType_Name(T value) {
  static_assert(::std::is_same<T, BamlHandleType>::value ||
                    ::std::is_integral<T>::value,
                "Incorrect type passed to BamlHandleType_Name().");
  return BamlHandleType_Name(static_cast<BamlHandleType>(value));
}
bool BamlHandleType_Parse(
    ::absl::string_view name, BamlHandleType* PROTOBUF_NONNULL value);

class BamlHandle final : public ::google::protobuf::MessageLite
 {
 public:
  inline BamlHandle() : BamlHandle(nullptr) {}
  ~BamlHandle() PROTOBUF_FINAL;

#if defined(PROTOBUF_CUSTOM_VTABLE)
  void operator delete(BamlHandle* PROTOBUF_NONNULL msg, std::destroying_delete_t) {
    SharedDtor(*msg);
    ::google::protobuf::internal::SizedDelete(msg, sizeof(BamlHandle));
  }
#endif

  template <typename = void>
  explicit PROTOBUF_CONSTEXPR BamlHandle(::google::protobuf::internal::ConstantInitialized);

  inline BamlHandle(const BamlHandle& from) : BamlHandle(nullptr, from) {}
  inline BamlHandle(BamlHandle&& from) noexcept
      : BamlHandle(nullptr, ::std::move(from)) {}
  inline BamlHandle& operator=(const BamlHandle& from) {
    CopyFrom(from);
    return *this;
  }
  inline BamlHandle& operator=(BamlHandle&& from) noexcept {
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

  static const BamlHandle& default_instance() {
    return *reinterpret_cast<const BamlHandle*>(
        &_BamlHandle_default_instance_);
  }
  static constexpr int kIndexInFileMessages = 0;
  friend void swap(BamlHandle& a, BamlHandle& b) { a.Swap(&b); }
  inline void Swap(BamlHandle* PROTOBUF_NONNULL other) {
    if (other == this) return;
    if (::google::protobuf::internal::CanUseInternalSwap(GetArena(), other->GetArena())) {
      InternalSwap(other);
    } else {
      ::google::protobuf::internal::GenericSwap(this, other);
    }
  }
  void UnsafeArenaSwap(BamlHandle* PROTOBUF_NONNULL other) {
    if (other == this) return;
    ABSL_DCHECK(GetArena() == other->GetArena());
    InternalSwap(other);
  }

  BamlHandle* PROTOBUF_NONNULL New(::google::protobuf::Arena* PROTOBUF_NULLABLE arena = nullptr) const {
    return ::google::protobuf::MessageLite::DefaultConstruct<BamlHandle>(arena);
  }
  void CopyFrom(const BamlHandle& from);
  void MergeFrom(const BamlHandle& from) { BamlHandle::MergeImpl(*this, from); }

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
  void InternalSwap(BamlHandle* PROTOBUF_NONNULL other);
 private:
  template <typename T>
  friend ::absl::string_view(::google::protobuf::internal::GetAnyMessageName)();
  static ::absl::string_view FullMessageName() { return "baml_bridge.cffi.v1.BamlHandle"; }

 protected:
  explicit BamlHandle(::google::protobuf::Arena* PROTOBUF_NULLABLE arena);
  BamlHandle(::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const BamlHandle& from);
  BamlHandle(
      ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, BamlHandle&& from) noexcept
      : BamlHandle(arena) {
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
    kHandleTypeFieldNumber = 2,
  };
  void clear_key() ;
  ::uint64_t key() const;
  void set_key(::uint64_t value);

  private:
  ::uint64_t _internal_key() const;
  void _internal_set_key(::uint64_t value);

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
  static const ::google::protobuf::internal::TcParseTable<1, 2,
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
        const BamlHandle& from_msg);
    ::google::protobuf::internal::HasBits<1> _has_bits_;
    ::google::protobuf::internal::CachedSize _cached_size_;
    ::uint64_t key_;
    int handle_type_;
    PROTOBUF_TSAN_DECLARE_MEMBER
  };
  union { Impl_ _impl_; };
  friend struct ::TableStruct_baml_5fbridge_2fcffi_2fv1_2fbaml_5fhandle_2eproto;
};

extern const ::google::protobuf::internal::ClassDataLite<31> BamlHandle_class_data_;

#ifdef __GNUC__
#pragma GCC diagnostic push
#pragma GCC diagnostic ignored "-Wstrict-aliasing"
#endif

inline void BamlHandle::clear_key() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.key_ = ::uint64_t{0u};
  _impl_._has_bits_[0] &= ~0x00000001u;
}
inline ::uint64_t BamlHandle::key() const {
  return _internal_key();
}
inline void BamlHandle::set_key(::uint64_t value) {
  _internal_set_key(value);
  _impl_._has_bits_[0] |= 0x00000001u;
}
inline ::uint64_t BamlHandle::_internal_key() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return _impl_.key_;
}
inline void BamlHandle::_internal_set_key(::uint64_t value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.key_ = value;
}

inline void BamlHandle::clear_handle_type() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.handle_type_ = 0;
  _impl_._has_bits_[0] &= ~0x00000002u;
}
inline ::baml_bridge::cffi::v1::BamlHandleType BamlHandle::handle_type() const {
  return _internal_handle_type();
}
inline void BamlHandle::set_handle_type(::baml_bridge::cffi::v1::BamlHandleType value) {
  _internal_set_handle_type(value);
  _impl_._has_bits_[0] |= 0x00000002u;
}
inline ::baml_bridge::cffi::v1::BamlHandleType BamlHandle::_internal_handle_type() const {
  ::google::protobuf::internal::TSanRead(&_impl_);
  return static_cast<::baml_bridge::cffi::v1::BamlHandleType>(_impl_.handle_type_);
}
inline void BamlHandle::_internal_set_handle_type(::baml_bridge::cffi::v1::BamlHandleType value) {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  _impl_.handle_type_ = value;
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
struct is_proto_enum<::baml_bridge::cffi::v1::BamlHandleType> : std::true_type {};

}
}

#include "google/protobuf/port_undef.inc"

#endif
