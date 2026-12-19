#ifndef BAML_DETAIL_PROTO_H_
#define BAML_DETAIL_PROTO_H_

#include <baml/detail/loader.h>

#include <algorithm>
#include <cstddef>
#include <cstdint>
#include <functional>
#include <memory>
#include <optional>
#include <string>
#include <utility>
#include <vector>

#include "baml_bridge/cffi/v1/baml_inbound.pb.h"
#include "baml_bridge/cffi/v1/baml_outbound.pb.h"

namespace baml {

struct invocation_options {
  std::function<uint64_t()> trace_key;
  std::function<void(::baml_bridge::cffi::v1::InboundValue&)> encode_cancel;
  std::optional<int64_t> timeout;
};

namespace detail {

namespace pb = ::baml_bridge::cffi::v1;

inline constexpr std::size_t wire_nesting_limit = 100;

inline constexpr std::size_t argument_depth = 2;
inline constexpr std::size_t result_depth = 1;

inline constexpr std::size_t value_nesting_limit = wire_nesting_limit / 2;

[[noreturn]] inline void refuse_too_deep() {
  throw bridge_error("BAML encode error: the value nests deeper than the " +
                     std::to_string(wire_nesting_limit) +
                     " nested messages the wire carries");
}

inline thread_local std::size_t encode_nesting_depth = 0;

class encode_level {
 public:
  encode_level() {
    if (encode_nesting_depth == value_nesting_limit) refuse_too_deep();
    ++encode_nesting_depth;
  }
  ~encode_level() { --encode_nesting_depth; }
  encode_level(const encode_level&) = delete;
  encode_level& operator=(const encode_level&) = delete;
};

inline std::size_t baml_ty_depth(const pb::BamlTy& ty) {
  const auto nested = [](const pb::BamlTy& child) {
    return 1 + baml_ty_depth(child);
  };
  const auto deepest = [&](const auto& children) {
    std::size_t depth = 0;
    for (const pb::BamlTy& child : children)
      depth = (std::max)(depth, nested(child));
    return depth;
  };
  switch (ty.ty_case()) {
    case pb::BamlTy::TY_NOT_SET:
      return 0;
    case pb::BamlTy::kPrimitive:
    case pb::BamlTy::kEnum:
    case pb::BamlTy::kLiteral:
    case pb::BamlTy::kUnknown:
    case pb::BamlTy::kMedia:
    case pb::BamlTy::kEnumVariant:
    case pb::BamlTy::kMetaType:
    case pb::BamlTy::kResource:
    case pb::BamlTy::kPromptAst:
    case pb::BamlTy::kTypeVar:
    case pb::BamlTy::kNever:
      return 1;
    case pb::BamlTy::kClassTy:
      return 1 + deepest(ty.class_ty().type_args());
    case pb::BamlTy::kTypeAlias:
      return 1 + deepest(ty.type_alias().type_args());
    case pb::BamlTy::kList:
      return 1 + (ty.list().has_item() ? nested(ty.list().item()) : 0);
    case pb::BamlTy::kTuple:
      return 1 + deepest(ty.tuple().items());
    case pb::BamlTy::kMap:
      return 1 +
             (std::max)(ty.map().has_key() ? nested(ty.map().key()) : 0,
                        ty.map().has_value() ? nested(ty.map().value()) : 0);
    case pb::BamlTy::kOptional:
      return 1 +
             (ty.optional().has_inner() ? nested(ty.optional().inner()) : 0);
    case pb::BamlTy::kUnion:
      return 1 + deepest(ty.union_().options());
    case pb::BamlTy::kInterface: {
      std::size_t bindings = 0;
      for (const pb::BamlTyAssociatedBinding& binding :
           ty.interface().bindings())
        bindings =
            (std::max)(bindings,
                       1 + (binding.has_ty() ? nested(binding.ty()) : 0));
      return 1 + (std::max)(deepest(ty.interface().type_args()), bindings);
    }
    case pb::BamlTy::kFunction: {
      const pb::BamlTyFunction& function = ty.function();
      std::size_t depth = 0;
      for (const pb::BamlTyFunctionParam& param : function.params())
        depth =
            (std::max)(depth, 1 + (param.has_ty() ? nested(param.ty()) : 0));
      if (function.has_ret()) depth = (std::max)(depth, nested(function.ret()));
      if (function.has_throws())
        depth = (std::max)(depth, nested(function.throws()));
      return 1 + depth;
    }
    case pb::BamlTy::kFuture:
      return 1 +
             (std::max)(ty.future().has_value() ? nested(ty.future().value())
                                                : 0,
                        ty.future().has_error() ? nested(ty.future().error())
                                                : 0);
    case pb::BamlTy::kAssociatedTypeProjection: {
      const pb::BamlTyAssociatedTypeProjection& projection =
          ty.associated_type_projection();
      return 1 +
             (std::max)(projection.has_base() ? nested(projection.base()) : 0,
                        projection.has_interface()
                            ? nested(projection.interface())
                            : 0);
    }
  }
  return 0;
}

inline std::size_t media_depth(const pb::BamlValueMedia& media) {
  switch (media.value_case()) {
    case pb::BamlValueMedia::VALUE_NOT_SET:
    case pb::BamlValueMedia::kUrl:
    case pb::BamlValueMedia::kBase64:
      return 0;
    case pb::BamlValueMedia::kFileContent:
      return 1;
  }
  return 0;
}

inline std::size_t prompt_simple_depth(
    const pb::BamlValuePromptAstSimple& simple) {
  switch (simple.value_case()) {
    case pb::BamlValuePromptAstSimple::VALUE_NOT_SET:
    case pb::BamlValuePromptAstSimple::kString:
      return 0;
    case pb::BamlValuePromptAstSimple::kMedia:
      return 1 + media_depth(simple.media());
    case pb::BamlValuePromptAstSimple::kMultiple: {
      std::size_t depth = 0;
      for (const pb::BamlValuePromptAstSimple& item : simple.multiple().items())
        depth = (std::max)(depth, 1 + prompt_simple_depth(item));
      return 1 + depth;
    }
  }
  return 0;
}

inline std::size_t prompt_depth(const pb::BamlValuePromptAst& prompt) {
  switch (prompt.value_case()) {
    case pb::BamlValuePromptAst::VALUE_NOT_SET:
      return 0;
    case pb::BamlValuePromptAst::kSimple:
      return 1 + prompt_simple_depth(prompt.simple());
    case pb::BamlValuePromptAst::kMessage:
      return 1 + (prompt.message().has_content()
                      ? 1 + prompt_simple_depth(prompt.message().content())
                      : 0);
    case pb::BamlValuePromptAst::kMultiple: {
      std::size_t depth = 0;
      for (const pb::BamlValuePromptAst& item : prompt.multiple().items())
        depth = (std::max)(depth, 1 + prompt_depth(item));
      return 1 + depth;
    }
  }
  return 0;
}

inline std::size_t inbound_value_depth(const pb::InboundValue& value);

inline std::size_t inbound_entry_depth(const pb::InboundMapEntry& entry) {
  const std::size_t key =
      entry.key_case() == pb::InboundMapEntry::kEnumKey ? 1 : 0;
  return (std::max)(key, entry.has_value()
                             ? 1 + inbound_value_depth(entry.value())
                             : 0);
}

inline std::size_t inbound_value_depth(const pb::InboundValue& value) {
  const std::size_t statement =
      value.has_value_type() ? 1 + baml_ty_depth(value.value_type()) : 0;
  std::size_t payload = 0;
  switch (value.value_case()) {
    case pb::InboundValue::VALUE_NOT_SET:
    case pb::InboundValue::kStringValue:
    case pb::InboundValue::kIntValue:
    case pb::InboundValue::kFloatValue:
    case pb::InboundValue::kBoolValue:
    case pb::InboundValue::kUint8ArrayValue:
    case pb::InboundValue::kBigintValue:
    case pb::InboundValue::kJsNumberValue:
      break;
    case pb::InboundValue::kEnumValue:
    case pb::InboundValue::kHandle:
      payload = 1;
      break;
    case pb::InboundValue::kListValue: {
      std::size_t items = 0;
      for (const pb::InboundValue& item : value.list_value().values())
        items = (std::max)(items, 1 + inbound_value_depth(item));
      payload = 1 + items;
      break;
    }
    case pb::InboundValue::kMapValue: {
      std::size_t entries = 0;
      for (const pb::InboundMapEntry& entry : value.map_value().entries())
        entries = (std::max)(entries, 1 + inbound_entry_depth(entry));
      payload = 1 + entries;
      break;
    }
    case pb::InboundValue::kClassValue: {
      std::size_t fields = 0;
      for (const pb::InboundMapEntry& field : value.class_value().fields())
        fields = (std::max)(fields, 1 + inbound_entry_depth(field));
      payload = 1 + fields;
      break;
    }
    case pb::InboundValue::kTyValue:
      payload = 1 + baml_ty_depth(value.ty_value());
      break;
    case pb::InboundValue::kMediaValue:
      payload = 1 + media_depth(value.media_value());
      break;
    case pb::InboundValue::kPromptAstValue:
      payload = 1 + prompt_depth(value.prompt_ast_value());
      break;
  }
  return (std::max)(statement, payload);
}

inline void require_fits_wire(const pb::InboundValue& value,
                              std::size_t enclosing) {
  if (enclosing + inbound_value_depth(value) > wire_nesting_limit)
    refuse_too_deep();
}

template <typename Visit>
void for_each_nominal(pb::BamlTy& ty, const Visit& visit) {
  const auto walk = [&](pb::BamlTy& child) { for_each_nominal(child, visit); };
  const auto walk_all = [&](auto& children) {
    for (pb::BamlTy& child : children) walk(child);
  };
  switch (ty.ty_case()) {
    case pb::BamlTy::kClassTy:
      visit(*ty.mutable_class_ty());
      walk_all(*ty.mutable_class_ty()->mutable_type_args());
      return;
    case pb::BamlTy::kEnum:
      visit(*ty.mutable_enum_());
      return;
    case pb::BamlTy::kTypeAlias:
      visit(*ty.mutable_type_alias());
      walk_all(*ty.mutable_type_alias()->mutable_type_args());
      return;
    case pb::BamlTy::kInterface: {
      pb::BamlTyInterface& interface_ty = *ty.mutable_interface();
      visit(interface_ty);
      walk_all(*interface_ty.mutable_type_args());
      for (pb::BamlTyAssociatedBinding& binding :
           *interface_ty.mutable_bindings())
        if (binding.has_ty()) walk(*binding.mutable_ty());
      return;
    }
    case pb::BamlTy::kEnumVariant:
      visit(*ty.mutable_enum_variant());
      return;
    case pb::BamlTy::kList:
      if (ty.list().has_item()) walk(*ty.mutable_list()->mutable_item());
      return;
    case pb::BamlTy::kTuple:
      walk_all(*ty.mutable_tuple()->mutable_items());
      return;
    case pb::BamlTy::kMap:
      if (ty.map().has_key()) walk(*ty.mutable_map()->mutable_key());
      if (ty.map().has_value()) walk(*ty.mutable_map()->mutable_value());
      return;
    case pb::BamlTy::kOptional:
      if (ty.optional().has_inner())
        walk(*ty.mutable_optional()->mutable_inner());
      return;
    case pb::BamlTy::kUnion:
      walk_all(*ty.mutable_union_()->mutable_options());
      return;
    case pb::BamlTy::kFunction: {
      pb::BamlTyFunction& function = *ty.mutable_function();
      for (pb::BamlTyFunctionParam& param : *function.mutable_params())
        if (param.has_ty()) walk(*param.mutable_ty());
      if (function.has_ret()) walk(*function.mutable_ret());
      if (function.has_throws()) walk(*function.mutable_throws());
      return;
    }
    case pb::BamlTy::kFuture:
      if (ty.future().has_value()) walk(*ty.mutable_future()->mutable_value());
      if (ty.future().has_error()) walk(*ty.mutable_future()->mutable_error());
      return;
    case pb::BamlTy::kAssociatedTypeProjection: {
      pb::BamlTyAssociatedTypeProjection& projection =
          *ty.mutable_associated_type_projection();
      if (projection.has_base()) walk(*projection.mutable_base());
      if (projection.has_interface()) walk(*projection.mutable_interface());
      return;
    }
    case pb::BamlTy::kPrimitive:
    case pb::BamlTy::kLiteral:
    case pb::BamlTy::kUnknown:
    case pb::BamlTy::kMedia:
    case pb::BamlTy::kMetaType:
    case pb::BamlTy::kResource:
    case pb::BamlTy::kPromptAst:
    case pb::BamlTy::kTypeVar:
    case pb::BamlTy::kNever:
    case pb::BamlTy::TY_NOT_SET:
      return;
  }
}

inline void release_live_heads(pb::BamlTy ty) {
  for_each_nominal(ty, [](const auto& nominal) {
    if (nominal.has_live()) api().handle_release(nominal.live());
  });
}

inline pb::BamlTy restate_live_heads(pb::BamlTy ty) {
  std::vector<uint64_t> cloned;
  try {
    for_each_nominal(ty, [&](auto& nominal) {
      if (!nominal.has_live()) return;
      uint64_t key = 0;
      if (api().handle_clone(nominal.live(), &key) != 0)
        throw bridge_error("type reference clone failed");
      cloned.push_back(key);
      nominal.set_live(key);
    });
  } catch (...) {
    for (const uint64_t key : cloned) api().handle_release(key);
    throw;
  }
  return ty;
}

template <typename Visit>
void for_each_type_value(pb::BamlOutboundValue& value, const Visit& visit) {
  switch (value.value_case()) {
    case pb::BamlOutboundValue::kTyValue:
      visit(*value.mutable_ty_value());
      return;
    case pb::BamlOutboundValue::kListValue:
      for (auto& item : *value.mutable_list_value()->mutable_items())
        for_each_type_value(item, visit);
      return;
    case pb::BamlOutboundValue::kTupleValue:
      for (auto& item : *value.mutable_tuple_value()->mutable_items())
        for_each_type_value(item, visit);
      return;
    case pb::BamlOutboundValue::kMapValue:
      for (auto& entry : *value.mutable_map_value()->mutable_entries())
        for_each_type_value(*entry.mutable_value(), visit);
      return;
    case pb::BamlOutboundValue::kClassValue:
      for (auto& field : *value.mutable_class_value()->mutable_fields())
        for_each_type_value(*field.mutable_value(), visit);
      return;
    case pb::BamlOutboundValue::kUnionVariantValue:
      if (value.union_variant_value().has_value())
        for_each_type_value(
            *value.mutable_union_variant_value()->mutable_value(), visit);
      return;
    default:
      return;
  }
}

inline bool is_host_handle(pb::BamlHandleType type) {
  return type == pb::HOST_VALUE_CALLABLE || type == pb::HOST_VALUE_OPAQUE;
}

inline void release_pin(const pb::BamlOutboundHandle& handle) {
  if (handle.pin() != 0) api().handle_release(handle.pin());
}

inline void release_borrowed(const pb::BamlOutboundValue& value) {
  switch (value.value_case()) {
    case pb::BamlOutboundValue::kTyValue:
      release_live_heads(value.ty_value());
      return;
    case pb::BamlOutboundValue::kHandleValue:
      if (is_host_handle(value.handle_value().handle_type()))
        release_pin(value.handle_value());
      return;
    case pb::BamlOutboundValue::kListValue:
      for (const auto& item : value.list_value().items())
        release_borrowed(item);
      return;
    case pb::BamlOutboundValue::kTupleValue:
      for (const auto& item : value.tuple_value().items())
        release_borrowed(item);
      return;
    case pb::BamlOutboundValue::kMapValue:
      for (const auto& entry : value.map_value().entries())
        release_borrowed(entry.value());
      return;
    case pb::BamlOutboundValue::kClassValue:
      for (const auto& field : value.class_value().fields())
        release_borrowed(field.value());
      return;
    case pb::BamlOutboundValue::kUnionVariantValue:
      release_borrowed(value.union_variant_value().value());
      return;
    case pb::BamlOutboundValue::VALUE_NOT_SET:
    case pb::BamlOutboundValue::kNullValue:
    case pb::BamlOutboundValue::kStringValue:
    case pb::BamlOutboundValue::kIntValue:
    case pb::BamlOutboundValue::kFloatValue:
    case pb::BamlOutboundValue::kBoolValue:
    case pb::BamlOutboundValue::kEnumValue:
    case pb::BamlOutboundValue::kLiteralValue:
    case pb::BamlOutboundValue::kMediaValue:
    case pb::BamlOutboundValue::kPromptAstValue:
    case pb::BamlOutboundValue::kUint8ArrayValue:
    case pb::BamlOutboundValue::kBigintValue:
      return;
  }
}

template <typename Visit>
void for_each_host_handle(pb::BamlOutboundValue& value, const Visit& visit) {
  if (value.has_handle_value() &&
      is_host_handle(value.handle_value().handle_type()))
    visit(*value.mutable_handle_value());
  if (value.has_list_value())
    for (auto& item : *value.mutable_list_value()->mutable_items())
      for_each_host_handle(item, visit);
  if (value.has_tuple_value())
    for (auto& item : *value.mutable_tuple_value()->mutable_items())
      for_each_host_handle(item, visit);
  if (value.has_map_value())
    for (auto& entry : *value.mutable_map_value()->mutable_entries())
      for_each_host_handle(*entry.mutable_value(), visit);
  if (value.has_class_value())
    for (auto& field : *value.mutable_class_value()->mutable_fields())
      for_each_host_handle(*field.mutable_value(), visit);
  if (value.has_union_variant_value())
    for_each_host_handle(*value.mutable_union_variant_value()->mutable_value(),
                         visit);
}

struct invocation_state {
  uint64_t key;
  pb::BamlOutboundValue cancel;
  explicit invocation_state(uint64_t key) : key(key) {}
  ~invocation_state();
};
inline thread_local std::shared_ptr<invocation_state> current_invocation_state;

inline void release_control_value(const pb::BamlOutboundValue& value) {
  switch (value.value_case()) {
    case pb::BamlOutboundValue::kHandleValue:
      if (is_host_handle(value.handle_value().handle_type()))
        release_pin(value.handle_value());
      else
        api().handle_release(value.handle_value().key());
      break;
    case pb::BamlOutboundValue::kListValue:
      for (const auto& v : value.list_value().items()) release_control_value(v);
      break;
    case pb::BamlOutboundValue::kTupleValue:
      for (const auto& v : value.tuple_value().items())
        release_control_value(v);
      break;
    case pb::BamlOutboundValue::kMapValue:
      for (const auto& v : value.map_value().entries())
        release_control_value(v.value());
      break;
    case pb::BamlOutboundValue::kClassValue:
      for (const auto& v : value.class_value().fields())
        release_control_value(v.value());
      break;
    case pb::BamlOutboundValue::kUnionVariantValue:
      release_control_value(value.union_variant_value().value());
      break;
    case pb::BamlOutboundValue::kTyValue:
      release_live_heads(value.ty_value());
      break;
    default:
      break;
  }
}

inline invocation_state::~invocation_state() {
  api().handle_release(key);
  release_control_value(cancel);
}

struct thrown_value {
  explicit thrown_value(pb::BamlOutboundValue owned) : wire(std::move(owned)) {}
  ~thrown_value() {
    try {
      release_control_value(wire);
    } catch (...) {
    }
  }
  thrown_value(const thrown_value&) = delete;
  thrown_value& operator=(const thrown_value&) = delete;

  pb::BamlOutboundValue wire;
};

inline std::shared_ptr<const thrown_value> take_thrown_value(
    pb::BamlOutboundValue& value) {
  pb::BamlOutboundValue owned;
  owned.Swap(&value);
  return std::make_shared<const thrown_value>(std::move(owned));
}

inline pb::BamlOutboundValue clone_control_value(
    const pb::BamlOutboundValue& value) {
  pb::BamlOutboundValue result(value);
  for_each_host_handle(result,
                       [](pb::BamlOutboundHandle& host) { host.clear_pin(); });
  std::function<void(pb::BamlOutboundValue*)> visit =
      [&](pb::BamlOutboundValue* item) {
        if (item->has_handle_value() &&
            !is_host_handle(item->handle_value().handle_type())) {
          uint64_t key = 0;
          if (api().handle_clone(item->handle_value().key(), &key) != 0)
            throw bridge_error("invocation handle clone failed");
          item->mutable_handle_value()->set_key(key);
        }
        if (item->has_list_value())
          for (auto& child : *item->mutable_list_value()->mutable_items())
            visit(&child);
        if (item->has_tuple_value())
          for (auto& child : *item->mutable_tuple_value()->mutable_items())
            visit(&child);
        if (item->has_map_value())
          for (auto& child : *item->mutable_map_value()->mutable_entries())
            visit(child.mutable_value());
        if (item->has_class_value())
          for (auto& child : *item->mutable_class_value()->mutable_fields())
            visit(child.mutable_value());
        if (item->has_union_variant_value())
          visit(item->mutable_union_variant_value()->mutable_value());
      };
  visit(&result);
  return result;
}
inline pb::BamlOutboundValue current_trace_context() {
  BamlBuffer buffer{};
  if (api().invocation_context(
          current_invocation_state ? current_invocation_state->key : 0,
          &buffer) != 0)
    throw error("invocation context read failed");
  pb::BamlOutboundValue value;
  const bool ok =
      value.ParseFromArray(buffer.ptr, static_cast<int>(buffer.len));
  api().free_buffer(buffer);
  if (!ok) throw error("invalid invocation context payload");
  return value;
}

inline const char* arm_name(pb::BamlOutboundValue::ValueCase c) {
  switch (c) {
    case pb::BamlOutboundValue::kNullValue:
    case pb::BamlOutboundValue::VALUE_NOT_SET:
      return "null";
    case pb::BamlOutboundValue::kStringValue:
      return "string";
    case pb::BamlOutboundValue::kIntValue:
      return "int";
    case pb::BamlOutboundValue::kFloatValue:
      return "float";
    case pb::BamlOutboundValue::kBoolValue:
      return "bool";
    case pb::BamlOutboundValue::kClassValue:
      return "class";
    case pb::BamlOutboundValue::kEnumValue:
      return "enum";
    case pb::BamlOutboundValue::kLiteralValue:
      return "literal";
    case pb::BamlOutboundValue::kListValue:
      return "list";
    case pb::BamlOutboundValue::kTupleValue:
      return "tuple";
    case pb::BamlOutboundValue::kMapValue:
      return "map";
    case pb::BamlOutboundValue::kUnionVariantValue:
      return "union variant";
    case pb::BamlOutboundValue::kHandleValue:
      return "handle";
    case pb::BamlOutboundValue::kMediaValue:
      return "media";
    case pb::BamlOutboundValue::kPromptAstValue:
      return "prompt ast";
    case pb::BamlOutboundValue::kUint8ArrayValue:
      return "bytes";
    case pb::BamlOutboundValue::kBigintValue:
      return "bigint";
    case pb::BamlOutboundValue::kTyValue:
      return "type";
  }
  return "?";
}

inline const pb::BamlOutboundValue& unwrap(const pb::BamlOutboundValue& v) {
  const pb::BamlOutboundValue* cur = &v;
  while (cur->value_case() == pb::BamlOutboundValue::kUnionVariantValue) {
    cur = &cur->union_variant_value().value();
  }
  return *cur;
}

}
}

#endif
