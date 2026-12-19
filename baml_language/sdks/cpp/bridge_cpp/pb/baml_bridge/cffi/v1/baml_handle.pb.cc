#include "baml_bridge/cffi/v1/baml_handle.pb.h"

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

inline constexpr BamlHandle::Impl_::Impl_(
    ::_pbi::ConstantInitialized) noexcept
      : _cached_size_{0},
        key_{::uint64_t{0u}},
        handle_type_{static_cast< ::baml_bridge::cffi::v1::BamlHandleType >(0)} {}

template <typename>
PROTOBUF_CONSTEXPR BamlHandle::BamlHandle(::_pbi::ConstantInitialized)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(BamlHandle_class_data_.base()),
#else
    : ::google::protobuf::MessageLite(),
#endif
      _impl_(::_pbi::ConstantInitialized()) {
}
struct BamlHandleDefaultTypeInternal {
  PROTOBUF_CONSTEXPR BamlHandleDefaultTypeInternal() : _instance(::_pbi::ConstantInitialized{}) {}
  ~BamlHandleDefaultTypeInternal() {}
  union {
    BamlHandle _instance;
  };
};

PROTOBUF_ATTRIBUTE_NO_DESTROY PROTOBUF_CONSTINIT
    PROTOBUF_ATTRIBUTE_INIT_PRIORITY1 BamlHandleDefaultTypeInternal _BamlHandle_default_instance_;
}
}
}
namespace baml_bridge {
namespace cffi {
namespace v1 {
PROTOBUF_CONSTINIT const uint32_t BamlHandleType_internal_data_[] = {
    65536u, 32u, 2090482u, };
static ::google::protobuf::internal::ExplicitlyConstructed<::std::string>
    BamlHandleType_strings[16] = {};

static const char BamlHandleType_names[] = {
    "ADT_FUNCTION_SPEC"
    "ADT_MEDIA_AUDIO"
    "ADT_MEDIA_IMAGE"
    "ADT_MEDIA_PDF"
    "ADT_MEDIA_VIDEO"
    "ADT_PROMPT_AST"
    "ADT_RUNTIME_VALUE"
    "ADT_TAGGED_HEAP_HANDLE"
    "FUNCTION_REF"
    "HANDLE_UNSPECIFIED"
    "HOST_VALUE_CALLABLE"
    "HOST_VALUE_OPAQUE"
    "HOST_VALUE_PIN"
    "INVOCATION_STATE"
    "TRACE_RESERVATION"
    "UNTAGGED_BEX_HEAP"
};

static const ::google::protobuf::internal::EnumEntry BamlHandleType_entries[] = {
    {{&BamlHandleType_names[0], 17}, 17},
    {{&BamlHandleType_names[17], 15}, 7},
    {{&BamlHandleType_names[32], 15}, 6},
    {{&BamlHandleType_names[47], 13}, 9},
    {{&BamlHandleType_names[60], 15}, 8},
    {{&BamlHandleType_names[75], 14}, 11},
    {{&BamlHandleType_names[89], 17}, 18},
    {{&BamlHandleType_names[106], 22}, 14},
    {{&BamlHandleType_names[128], 12}, 5},
    {{&BamlHandleType_names[140], 18}, 0},
    {{&BamlHandleType_names[158], 19}, 15},
    {{&BamlHandleType_names[177], 17}, 16},
    {{&BamlHandleType_names[194], 14}, 21},
    {{&BamlHandleType_names[208], 16}, 19},
    {{&BamlHandleType_names[224], 17}, 20},
    {{&BamlHandleType_names[241], 17}, 2},
};

static const int BamlHandleType_entries_by_number[] = {
    9,
    15,
    8,
    2,
    1,
    4,
    3,
    5,
    7,
    10,
    11,
    0,
    6,
    13,
    14,
    12,
};

const ::std::string& BamlHandleType_Name(BamlHandleType value) {
  static const bool kDummy = ::google::protobuf::internal::InitializeEnumStrings(
      BamlHandleType_entries, BamlHandleType_entries_by_number, 16,
      BamlHandleType_strings);
  (void)kDummy;

  int idx = ::google::protobuf::internal::LookUpEnumName(BamlHandleType_entries,
                                  BamlHandleType_entries_by_number,
                                  16, value);
  return idx == -1 ? ::google::protobuf::internal::GetEmptyString() : BamlHandleType_strings[idx].get();
}

bool BamlHandleType_Parse(::absl::string_view name, BamlHandleType* PROTOBUF_NONNULL value) {
  int int_value;
  bool success = ::google::protobuf::internal::LookUpEnumValue(
      BamlHandleType_entries, 16, name, &int_value);
  if (success) {
    *value = static_cast<BamlHandleType>(int_value);
  }
  return success;
}

class BamlHandle::_Internal {
 public:
  using HasBits =
      decltype(::std::declval<BamlHandle>()._impl_._has_bits_);
  static constexpr ::int32_t kHasBitsOffset =
      8 * PROTOBUF_FIELD_OFFSET(BamlHandle, _impl_._has_bits_);
};

BamlHandle::BamlHandle(::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlHandle_class_data_.base()) {
#else
    : ::google::protobuf::MessageLite(arena) {
#endif
  SharedCtor(arena);
}
BamlHandle::BamlHandle(
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena, const BamlHandle& from)
#if defined(PROTOBUF_CUSTOM_VTABLE)
    : ::google::protobuf::MessageLite(arena, BamlHandle_class_data_.base()),
#else
    : ::google::protobuf::MessageLite(arena),
#endif
      _impl_(from._impl_) {
  _internal_metadata_.MergeFrom<std::string>(
      from._internal_metadata_);
}
PROTOBUF_NDEBUG_INLINE BamlHandle::Impl_::Impl_(
    ::google::protobuf::internal::InternalVisibility visibility,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena)
      : _cached_size_{0} {}

inline void BamlHandle::SharedCtor(::_pb::Arena* PROTOBUF_NULLABLE arena) {
  new (&_impl_) Impl_(internal_visibility(), arena);
  ::memset(reinterpret_cast<char *>(&_impl_) +
               offsetof(Impl_, key_),
           0,
           offsetof(Impl_, handle_type_) -
               offsetof(Impl_, key_) +
               sizeof(Impl_::handle_type_));
}
BamlHandle::~BamlHandle() {
  SharedDtor(*this);
}
inline void BamlHandle::SharedDtor(MessageLite& self) {
  BamlHandle& this_ = static_cast<BamlHandle&>(self);
  this_._internal_metadata_.Delete<std::string>();
  ABSL_DCHECK(this_.GetArena() == nullptr);
  this_._impl_.~Impl_();
}

inline void* PROTOBUF_NONNULL BamlHandle::PlacementNew_(
    const void* PROTOBUF_NONNULL, void* PROTOBUF_NONNULL mem,
    ::google::protobuf::Arena* PROTOBUF_NULLABLE arena) {
  return ::new (mem) BamlHandle(arena);
}
constexpr auto BamlHandle::InternalNewImpl_() {
  return ::google::protobuf::internal::MessageCreator::ZeroInit(sizeof(BamlHandle),
                                            alignof(BamlHandle));
}
constexpr auto BamlHandle::InternalGenerateClassData_() {
  return ::google::protobuf::internal::ClassDataLite<31>{
      {
          &_BamlHandle_default_instance_._instance,
          &_table_.header,
          nullptr,
          nullptr,
          &BamlHandle::MergeImpl,
          ::google::protobuf::MessageLite::GetNewImpl<BamlHandle>(),
#if defined(PROTOBUF_CUSTOM_VTABLE)
          &BamlHandle::SharedDtor,
          ::google::protobuf::MessageLite::GetClearImpl<BamlHandle>(), &BamlHandle::ByteSizeLong,
              &BamlHandle::_InternalSerialize,
#endif
          PROTOBUF_FIELD_OFFSET(BamlHandle, _impl_._cached_size_),
          true,
      },
      "baml_bridge.cffi.v1.BamlHandle",
  };
}

PROTOBUF_CONSTINIT
PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::google::protobuf::internal::ClassDataLite<31> BamlHandle_class_data_ =
    BamlHandle::InternalGenerateClassData_();

PROTOBUF_ATTRIBUTE_WEAK const ::google::protobuf::internal::ClassData* PROTOBUF_NONNULL
BamlHandle::GetClassData() const {
  return BamlHandle_class_data_.base();
}
PROTOBUF_CONSTINIT PROTOBUF_ATTRIBUTE_INIT_PRIORITY1
const ::_pbi::TcParseTable<1, 2, 0, 0, 2>
BamlHandle::_table_ = {
  {
    PROTOBUF_FIELD_OFFSET(BamlHandle, _impl_._has_bits_),
    0,
    2, 8,
    offsetof(decltype(_table_), field_lookup_table),
    4294967292,
    offsetof(decltype(_table_), field_entries),
    2,
    0,
    offsetof(decltype(_table_), field_names),
    BamlHandle_class_data_.base(),
    nullptr,
    ::_pbi::TcParser::GenericFallbackLite,
    #ifdef PROTOBUF_PREFETCH_PARSE_TABLE
    ::_pbi::TcParser::GetTable<::baml_bridge::cffi::v1::BamlHandle>(),
    #endif
  }, {{
    {::_pbi::TcParser::FastV32S1,
     {16, 1, 0, PROTOBUF_FIELD_OFFSET(BamlHandle, _impl_.handle_type_)}},
    {::_pbi::TcParser::FastV64S1,
     {8, 0, 0, PROTOBUF_FIELD_OFFSET(BamlHandle, _impl_.key_)}},
  }}, {{
    65535, 65535
  }}, {{
    {PROTOBUF_FIELD_OFFSET(BamlHandle, _impl_.key_), _Internal::kHasBitsOffset + 0, 0,
    (0 | ::_fl::kFcOptional | ::_fl::kUInt64)},
    {PROTOBUF_FIELD_OFFSET(BamlHandle, _impl_.handle_type_), _Internal::kHasBitsOffset + 1, 0,
    (0 | ::_fl::kFcOptional | ::_fl::kOpenEnum)},
  }},
  {{
  }},
};
PROTOBUF_NOINLINE void BamlHandle::Clear() {
  ::google::protobuf::internal::TSanWrite(&_impl_);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  cached_has_bits = _impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000003u) != 0) {
    ::memset(&_impl_.key_, 0, static_cast<::size_t>(
        reinterpret_cast<char*>(&_impl_.handle_type_) -
        reinterpret_cast<char*>(&_impl_.key_)) + sizeof(_impl_.handle_type_));
  }
  _impl_._has_bits_.Clear();
  _internal_metadata_.Clear<std::string>();
}

#if defined(PROTOBUF_CUSTOM_VTABLE)
::uint8_t* PROTOBUF_NONNULL BamlHandle::_InternalSerialize(
    const ::google::protobuf::MessageLite& base, ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) {
  const BamlHandle& this_ = static_cast<const BamlHandle&>(base);
#else
::uint8_t* PROTOBUF_NONNULL BamlHandle::_InternalSerialize(
    ::uint8_t* PROTOBUF_NONNULL target,
    ::google::protobuf::io::EpsCopyOutputStream* PROTOBUF_NONNULL stream) const {
  const BamlHandle& this_ = *this;
#endif
  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  if ((this_._impl_._has_bits_[0] & 0x00000001u) != 0) {
    if (this_._internal_key() != 0) {
      target = stream->EnsureSpace(target);
      target = ::_pbi::WireFormatLite::WriteUInt64ToArray(
          1, this_._internal_key(), target);
    }
  }

  if ((this_._impl_._has_bits_[0] & 0x00000002u) != 0) {
    if (this_._internal_handle_type() != 0) {
      target = stream->EnsureSpace(target);
      target = ::_pbi::WireFormatLite::WriteEnumToArray(
          2, this_._internal_handle_type(), target);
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
::size_t BamlHandle::ByteSizeLong(const MessageLite& base) {
  const BamlHandle& this_ = static_cast<const BamlHandle&>(base);
#else
::size_t BamlHandle::ByteSizeLong() const {
  const BamlHandle& this_ = *this;
#endif
  ::size_t total_size = 0;

  ::uint32_t cached_has_bits = 0;
  (void)cached_has_bits;

  ::_pbi::Prefetch5LinesFrom7Lines(&this_);
  cached_has_bits = this_._impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000003u) != 0) {
    if ((cached_has_bits & 0x00000001u) != 0) {
      if (this_._internal_key() != 0) {
        total_size += ::_pbi::WireFormatLite::UInt64SizePlusOne(
            this_._internal_key());
      }
    }
    if ((cached_has_bits & 0x00000002u) != 0) {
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

void BamlHandle::MergeImpl(::google::protobuf::MessageLite& to_msg, const ::google::protobuf::MessageLite& from_msg) {
  auto* const _this = static_cast<BamlHandle*>(&to_msg);
  auto& from = static_cast<const BamlHandle&>(from_msg);
  ABSL_DCHECK_NE(&from, _this);
  ::uint32_t cached_has_bits = 0;
  (void) cached_has_bits;

  cached_has_bits = from._impl_._has_bits_[0];
  if ((cached_has_bits & 0x00000003u) != 0) {
    if ((cached_has_bits & 0x00000001u) != 0) {
      if (from._internal_key() != 0) {
        _this->_impl_.key_ = from._impl_.key_;
      }
    }
    if ((cached_has_bits & 0x00000002u) != 0) {
      if (from._internal_handle_type() != 0) {
        _this->_impl_.handle_type_ = from._impl_.handle_type_;
      }
    }
  }
  _this->_impl_._has_bits_[0] |= cached_has_bits;
  _this->_internal_metadata_.MergeFrom<std::string>(from._internal_metadata_);
}

void BamlHandle::CopyFrom(const BamlHandle& from) {
  if (&from == this) return;
  Clear();
  MergeFrom(from);
}


void BamlHandle::InternalSwap(BamlHandle* PROTOBUF_RESTRICT PROTOBUF_NONNULL other) {
  using ::std::swap;
  _internal_metadata_.InternalSwap(&other->_internal_metadata_);
  swap(_impl_._has_bits_[0], other->_impl_._has_bits_[0]);
  ::google::protobuf::internal::memswap<
      PROTOBUF_FIELD_OFFSET(BamlHandle, _impl_.handle_type_)
      + sizeof(BamlHandle::_impl_.handle_type_)
      - PROTOBUF_FIELD_OFFSET(BamlHandle, _impl_.key_)>(
          reinterpret_cast<char*>(&_impl_.key_),
          reinterpret_cast<char*>(&other->_impl_.key_));
}

}
}
}
namespace google {
namespace protobuf {
}
}
#include "google/protobuf/port_undef.inc"
