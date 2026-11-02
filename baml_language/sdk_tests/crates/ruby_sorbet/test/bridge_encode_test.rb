# frozen_string_literal: true

require "minitest/autorun"
require "timeout"
require "sorbet-runtime"
$LOAD_PATH.unshift File.expand_path("../../../../sdks/ruby/bridge_ruby/lib", __dir__)
require "baml/bridge"

class BridgeEncodeTest < Minitest::Test
  Encode = Baml::Bridge::Encode
  Wire = BamlBridge::Cffi::V1
  Protocol = Baml::Bridge::Protocol

  class Color < T::Enum
    enums do
      Red = new("red")
      Blue = new("blue")
    end
  end
  Box = Struct.new(:value, :note, keyword_init: true)

  class Registry
    def initialize
      @types = {}
      @fields = {}
      @aliases = {}
      @normalized_aliases = {}
      @crossings = {}
    end

    def define(type, name, fields = nil, crossing: :fields)
      @types[type] = [name, fields]
      @fields[name] = fields
      @crossings[name] = crossing
    end

    def class_crossing(name)
      @crossings.fetch(name, :fields)
    end

    def define_alias(name, body, recursive: false)
      @aliases[name] = [body, recursive]
      @normalized_aliases.clear
    end

    def normalized_alias(name)
      @normalized_aliases[name] ||= yield @aliases[name]
    end

    def alias_definition(name)
      @aliases[name]
    end

    def encoding_type(type)
      @types.fetch(type, [nil, nil])
    end

    def encoding_fields(name)
      @fields.fetch(name)
    end

    def enum_values(_name)
      %w[red blue]
    end
  end

  class Api
    attr_reader :cloned, :released

    def initialize
      @cloned = []
      @released = []
    end

    def handle_clone(key)
      @cloned << key
      key
    end

    def handle_release(key)
      @released << key
    end
  end

  def setup
    @registry = Registry.new
    @registry.define(Color, "user.Color")
    @registry.define(Box, "user.Box", {
      "value" => [:value, [:param, 0, "T"]],
      "note" => [:note, [:union, [[:null], [:string]]]]
    })
  end

  def test_scope_close_defers_kill_until_every_release_and_stays_idempotent
    entered, resume = Queue.new, Queue.new
    api = Api.new
    api.define_singleton_method(:handle_release) do |key|
      super(key)
      if key == 41
        entered << Thread.current
        resume.pop(timeout: 5) or raise "scope close did not resume"
      end
    end
    scope = Baml::Bridge::EncodingScope.new
    [41, 42, 43].each { |key| scope.own(api, key) }
    worker = Thread.new { scope.close }
    assert_same worker, entered.pop(timeout: 5)
    worker.kill
    resume << true
    assert worker.join(5), "scope close did not finish"
    assert_equal [41, 42, 43], api.released
    scope.close
    assert_equal [41, 42, 43], api.released
  ensure
    resume << true if resume
    worker&.kill
    worker&.join(5)
    scope&.close
  end

  def test_opaque_instances_are_equal_by_engine_object_even_after_close
    lock = Class.new(Baml::Opaque)
    first = lock.__baml_wrap(Baml::Handle.new(Api.new, 41, :ADT_RUNTIME_VALUE))
    same = lock.__baml_wrap(Baml::Handle.new(Api.new, 41, :ADT_RUNTIME_VALUE))
    other = lock.__baml_wrap(Baml::Handle.new(Api.new, 42, :ADT_RUNTIME_VALUE))
    assert_equal first, same
    refute_equal first, other
    refute_equal first, Class.new(Baml::Opaque).__baml_wrap(Baml::Handle.new(Api.new, 41, :ADT_RUNTIME_VALUE))
    index = { first => 1 }
    first.__baml_handle.close
    assert_equal 1, index[first]
    assert_equal 1, index[same]
    assert_raises(NoMethodError) { lock.new }
  end

  def test_opaque_instances_fit_only_their_class_or_an_open_slot
    lock = Class.new(Baml::Opaque)
    @registry.define(lock, "user.Lock", {}, crossing: :opaque)
    value = lock.__baml_wrap(Baml::Handle.new(Api.new, 41, :ADT_RUNTIME_VALUE))
    scope = Baml::Bridge::EncodingScope.new
    own = [:class, "user.Lock", []]
    assert_equal :ADT_RUNTIME_VALUE, encode(value, own, scope: scope).handle.handle_type
    assert_raises(Encode::Refusal) { encode(value, [:int], scope: scope) }
    # The pair can't hold locks, so the list arm takes them.
    pair_or_list = union([:tuple, [[:int], [:int]]], [:list, own])
    assert_equal [:list, own], Encode::Slot.from_wire(encode([value, value], pair_or_list, scope: scope).value_type)
    assert_equal [:list, own], Encode::Slot.from_wire(encode([value], scope: scope).value_type)
  ensure
    scope&.submitted!
  end

  def test_scope_attempts_every_release_before_raising_the_first_error
    api = Api.new
    failure = RuntimeError.new("release failed")
    api.define_singleton_method(:handle_release) do |key|
      super(key)
      raise failure if key == 1
    end
    scope = Baml::Bridge::EncodingScope.new
    [1, 2, 3].each { |key| scope.own(api, key) }
    assert_same failure, assert_raises(RuntimeError) { scope.close }
    assert_equal [1, 2, 3], api.released
    scope.close
    assert_equal [1, 2, 3], api.released
  end

  def test_untyped_binary_strings_are_bytes_even_when_valid_utf8
    ["\xff".b, "café".b].each do |value|
      assert_equal value, encode(value, [:unknown]).uint8array_value
      assert_equal value, encode([value], [:list, [:unknown]]).list_value.values.first.uint8array_value
    end
  end

  def test_legacy_text_converts_to_utf8_only_for_text_slots
    value = "caf\xe9".b.force_encoding("Windows-1252")
    assert_equal "café", encode(value, [:string]).string_value
    assert_equal "café", encode({ value => 1 }).map_value.entries.first.string_key
    assert_equal "caf\xe9".b, encode(value, [:bytes]).uint8array_value
    unmapped = "\x81".b.force_encoding("Windows-1252")
    assert_equal "\x81".b, encode(unmapped, union([:string], [:bytes])).uint8array_value
  end

  def test_unconvertible_text_is_refused_before_cloning_handles
    api = Api.new
    handle = Baml::Handle.new(api, 41, :ADT_TAGGED_HEAP_HANDLE)
    scope = Baml::Bridge::EncodingScope.new
    unmapped = "\x81".b.force_encoding("Windows-1252")
    error = assert_raises(Encode::Refusal) do
      Protocol.encode_call(1, "user.text", { "first" => handle, "items" => [unmapped] }, scope: scope)
    end
    assert_includes error.message, "items[0]"
    assert_includes error.message, "UTF-8"
    assert_empty api.cloned
  ensure
    scope&.close
    handle&.close
  end

  def test_media_text_accepts_binary_utf8_and_reports_invalid_fields
    image = Baml::Image.from_file_content("café.png".b, "YQ==")
    assert_equal "café.png", encode(image, [:media, :image]).media_value.file_content.name
    assert_equal Encoding::BINARY, image.name.encoding
    assert_equal "https://example.com/café", encode(Baml::Image.from_url("https://example.com/café".b)).media_value.url
    invalid = Baml::Image.from_file_content("\xff.png".b, "YQ==")
    error = assert_raises(Encode::Refusal) { encode(invalid) }
    assert_includes error.message, "argument.name"
  end

  def test_string_slots_validate_binary_utf8_values_and_keys
    assert_equal "café", encode("café".b, [:string]).string_value
    assert_raises(TypeError) { encode("\xff".b, [:string]) }
    slot = [:map, [:string], [:int]]
    assert_equal "café", encode({ "café".b => 1 }, slot).map_value.entries.first.string_key
    assert_raises(TypeError) { encode({ "\xff".b => 1 }, slot) }
  end

  def test_alias_normalization_is_cached_per_registry_and_invalidated_on_definition
    @registry.define_alias("user.A", [:list, [:int]])
    @registry.define_alias("user.B", [:map, [:string], [:alias, "user.A"]])
    first = Encode::Slot.stated_form([:alias, "user.B"], @registry)
    assert_same first, Encode::Slot.stated_form([:alias, "user.B"], @registry)
    @registry.define_alias("user.A", [:string])
    assert_equal [:map, [:string], [:string]], Encode::Slot.stated_form([:alias, "user.B"], @registry)
    other = Registry.new
    other.define_alias("user.B", [:bool])
    assert_equal [:bool], Encode::Slot.stated_form([:alias, "user.B"], other)
  end

  def test_alias_cache_does_not_publish_a_normalization_from_before_redefinition
    name = "user.CacheRace"
    Protocol.define_alias(name, [:int])
    entered, resume = Queue.new, Queue.new
    normalizer = Thread.new do
      Protocol.normalized_alias(name) do |definition|
        entered << true
        resume.pop
        definition.first
      end
    end
    Timeout.timeout(5) { entered.pop }
    Protocol.define_alias(name, [:string])
    resume << true
    assert_equal [:int], normalizer.value
    assert_equal [:string], Encode::Slot.stated_form([:alias, name], Protocol)
  ensure
    resume << true if resume
    normalizer&.join(5)
  end

  def test_expanding_aliases_spend_the_planning_budget_even_with_a_warm_cache
    @registry.define_alias("user.A0", [:int])
    1.upto(14) do |index|
      previous = [:alias, "user.A#{index - 1}"]
      @registry.define_alias("user.A#{index}", union([:list, previous], [:map, [:string], previous]))
    end
    tree = Encode::Read.new(@registry).read([], "alias")
    2.times do
      Timeout.timeout(1) do
        error = assert_raises(Encode::Fault) { Encode::Plan.new(@registry, budget: 10).plan(tree, [:alias, "user.A14"]) }
        assert_includes error.message, "planning-step budget"
      end
    end
    # Prime a smaller alias, then ensure cache hits cannot evade later union work.
    Encode::Slot.stated_form([:alias, "user.A6"], @registry)
    Timeout.timeout(1) do
      assert_raises(Encode::Fault) { Encode::Plan.new(@registry, budget: 10).plan(tree, [:alias, "user.A6"]) }
    end
  end

  def expanding_aliases(depth)
    @registry.define_alias("user.Deep0", [:int])
    1.upto(depth) do |index|
      previous = [:alias, "user.Deep#{index - 1}"]
      @registry.define_alias("user.Deep#{index}", union([:list, previous], [:map, [:string], previous]))
    end
  end

  def plan_alias_or_refuse(tree, slot)
    assert_equal :list, Encode::Plan.new(@registry).plan(tree, slot).kind
  rescue Encode::Fault => error
    assert_includes error.message, "planning-step budget"
  end

  def test_default_budget_bounds_direct_aliases_and_warm_cache_repeats
    expanding_aliases(16)
    tree = Encode::Read.new(@registry).read([], "alias")
    2.times do
      Timeout.timeout(0.75) do
        assert_equal :list, Encode::Plan.new(@registry).plan(tree, [:alias, "user.Deep14"]).kind
        plan_alias_or_refuse(tree, [:alias, "user.Deep16"])
      end
      Timeout.timeout(0.1) do
        error = assert_raises(Encode::Fault) { Encode::Plan.new(@registry, budget: 10).plan(tree, [:alias, "user.Deep14"]) }
        assert_includes error.message, "planning-step budget"
      end
    end
  end

  def test_class_field_alias_normalization_spends_the_budget
    expanding_aliases(18)
    klass = Class.new(Struct.new(:items))
    @registry.define(klass, "user.DeepField", { "items" => [:items, [:alias, "user.Deep18"]] })
    tree = Encode::Read.new(@registry).read(klass.new([]), "field")
    2.times do
      Timeout.timeout(0.1) do
        error = assert_raises(Encode::Fault) { Encode::Plan.new(@registry, budget: 10).plan(tree, [:class, "user.DeepField", []]) }
        assert_includes error.message, "planning-step budget"
      end
    end
  end

  def test_scalars_follow_the_slot_and_the_hosts_rules
    [[nil, :null, nil], [true, :bool, :bool_value], [false, :bool, :bool_value],
     [7, :int, :int_value], [2.5, :float, :float_value], ["text", :string, :string_value]].each do |value, kind, arm|
      encoded = encode(value, [kind])
      arm ? assert_equal(arm, encoded.value) : assert_nil(encoded.value)
      assert_nil encoded.value_type
      assert_equal value, encoded.public_send(arm) if arm
    end
    assert_equal 7.0, encode(7, [:float]).float_value
    assert_raises(TypeError) { encode(true, [:int]) }
    assert_raises(TypeError) { encode(1.0, [:int]) }
    assert_raises(TypeError) { encode(2**62, [:int]) }
    assert_equal -(2**62), encode(-(2**62), [:int]).int_value
    assert_equal 2**62 - 1, encode(2**62 - 1, [:int]).int_value
    assert_raises(TypeError) { encode(Object.new) }
  end

  def test_integer_to_float_conversion_is_exact_at_any_magnitude
    assert_raises(TypeError) { encode(2**53 + 1, [:float]) }
    [2**53, 2**63, 2**80, -(2**80)].each do |value|
      assert_equal value.to_f, encode(value, [:float]).float_value
    end
    assert_raises(TypeError) { encode(2**1024, [:float]) }
  end

  def test_enums_take_members_as_is_and_strings_by_conversion
    [Color::Red, "red"].each do |value|
      encoded = encode(value, [:enum, "user.Color"])
      assert_equal "user.Color", encoded.enum_value.name
      assert_equal "red", encoded.enum_value.value
      assert_nil encoded.value_type
    end
    assert_raises(TypeError) { encode("green", [:enum, "user.Color"]) }
    assert_raises(TypeError) { encode(Color::Red, [:enum, "user.Other"]) }
  end

  def test_literals_are_matched_exactly
    [7, "draft", true, false].each do |value|
      assert_nil encode(value, [:literal, value]).value_type
    end
    assert_raises(TypeError) { encode(8, [:literal, 7]) }
    assert_raises(TypeError) { encode(1, [:literal, true]) }
    assert_raises(TypeError) { encode(1.0, [:literal, 1.0]) }
    assert_equal :int_value, encode(1, union([:literal, 1.0], [:literal, 1])).value
  end

  def test_bigint_literal_types_are_decimal_while_values_stay_hex
    [42, -42, 2**80].each do |value|
      slot = [:literal, :bigint, value]
      wire = Encode::Slot.to_wire(slot)
      assert_equal value.to_s(10), wire.literal.bigint_value
      assert_equal slot, Encode::Slot.from_wire(Wire::BamlTy.new(literal: { bigint_value: value.to_s(10) }))
      assert_equal value.to_s(16), encode(value, slot).bigint_value
      assert_equal value, Protocol.decode_value(Wire::BamlOutboundValue.new(literal_value: { bigint_value: value.to_s(16) }))
    end
  end

  def test_media_equality_includes_kind_and_every_content_field
    image = Baml::Image.from_url("https://example.com/image", mime_type: "image/png")
    same = Baml::Image.from_url("https://example.com/image", mime_type: "image/png")
    assert_equal image, same
    assert image.eql?(same)
    assert_equal image.hash, same.hash
    assert_equal 1, { image => 1 }[same]
    [Baml::Audio.from_url(image.url, mime_type: image.mime_type),
     Baml::Image.from_url(image.url), Baml::Image.from_url("other", mime_type: image.mime_type),
     Baml::Image.from_base64("YQ=="), Baml::Image.from_file_content("image.png", "YQ==")].each do |other|
      refute_equal image, other
      refute image.eql?(other)
    end
    refute_equal Baml::Image.from_base64("YQ=="), Baml::Image.from_base64("Yg==")
    refute_equal Baml::Image.from_file_content("a.png", "YQ=="), Baml::Image.from_file_content("b.png", "YQ==")
  end

  def test_bigints_bytes_and_literal_kinds_follow_the_slot
    [7, 2**62, -(2**80)].each do |value|
      result = encode(value, [:bigint])
      assert_equal value.to_s(16), result.bigint_value
      assert_nil result.value_type
    end
    assert_equal :bigint_value, encode(2**62).value
    assert_equal :int_value, encode(7, union([:bigint], [:int])).value
    assert_equal "2a", encode(42, [:literal, :bigint, 42]).bigint_value
    assert_raises(TypeError) { encode(43, [:literal, :bigint, 42]) }
    assert_equal :int_value, encode(42, union([:literal, :bigint, 42], [:literal, 42])).value
    assert_equal :uint8array_value, encode("ab".b).value
    assert_equal :string_value, encode("ab".b, [:string]).value
    assert_equal :uint8array_value, encode("ab", [:bytes]).value
    assert_equal :string_value, encode("ab", union([:bytes], [:string])).value
    assert_equal :uint8array_value, encode("ab".b, union([:string], [:bytes])).value
    assert_equal [:list, [:bytes]], type_of(["ab".b])
  end

  def test_bytes_convert_to_text_only_when_valid_utf8_including_map_keys
    assert_raises(Encode::Refusal) { encode("\xff".b, [:string]) }
    assert_raises(Encode::Refusal) { encode({ "\xff".b => 1 }) }
    assert_equal "café", encode("café".b, [:string]).string_value
    [[:unknown], [:map, [:string], [:int]]].each do |slot|
      result = encode({ "café".b => 1 }, slot)
      assert_equal "café", result.map_value.entries.first.string_key
      assert_equal Encoding::UTF_8, result.map_value.entries.first.string_key.encoding
    end
    assert_equal :uint8array_value, encode("\xff".b).value
  end

  def test_binary_strings_do_not_convert_to_enums
    assert_raises(Encode::Refusal) { encode("red".b, [:enum, "user.Color"]) }
    assert_equal :string_value, encode("red".b, union([:enum, "user.Color"], [:string])).value
  end

  def test_enum_variants_admit_only_the_named_variant
    [Color::Red, "red"].each do |value|
      assert_equal "red", encode(value, [:enum_variant, "user.Color", "red"]).enum_value.value
      assert_raises(TypeError) { encode(value, [:enum_variant, "user.Color", "blue"]) }
      assert_equal "red", encode(value, union([:enum_variant, "user.Color", "blue"], [:enum_variant, "user.Color", "red"])).enum_value.value
    end
  end

  def test_recursive_aliases_are_judged_by_their_bodies_and_terminate
    rec = [:alias, "user.Rec"]
    @registry.define_alias("user.Rec", union([:int], [:list, rec]), recursive: true)
    result = encode([1, [2]], rec)
    assert_equal [:list, rec], Encode::Slot.from_wire(result.value_type)
    assert_equal [:list, rec], Encode::Slot.from_wire(result.list_value.values.last.value_type)
    assert_raises(TypeError) { encode(["not an int"], rec) }
    @registry.define_alias("user.Ints", [:list, [:int]])
    assert_equal [:list, [:int]], type_of([1], [:alias, "user.Ints"])
    @registry.define_alias("user.Number", [:int])
    assert_equal [:list, [:int]], Encode::Slot.stated_form([:list, [:alias, "user.Number"]], @registry)

    a, b = [:alias, "user.A"], [:alias, "user.B"]
    @registry.define_alias("user.A", b, recursive: true)
    @registry.define_alias("user.B", a, recursive: true)
    assert_raises(TypeError) { encode(1, a) }
    @registry.define_alias("user.A", union(b, [:list, a]), recursive: true)
    assert_equal [:list, a], type_of([[]], a)
    assert_raises(TypeError) { encode([1], a) }
    @registry.define_alias("user.A", b)
    @registry.define_alias("user.B", a)
    assert_raises(Encode::Fault) { encode(1, a) }
  end

  def test_default_budget_bounds_overlapping_mutually_recursive_alias_trials
    a, b = [:alias, "user.A"], [:alias, "user.B"]
    @registry.define_alias("user.A", union([:list, a], [:list, b], [:int]), recursive: true)
    @registry.define_alias("user.B", union([:list, a], [:list, b], [:string]), recursive: true)
    tree = Encode::Read.new(@registry).read(30.times.reduce(1) { |value, _| [value] }, "recursive")
    error = Timeout.timeout(15) do
      assert_raises(Encode::Fault) { Encode::Plan.new(@registry).plan(tree, a) }
    end
    assert_includes error.message, "planning-step budget"
  end

  def test_overlapping_mutually_recursive_alias_trials_share_the_planning_budget
    a, b = [:alias, "user.A"], [:alias, "user.B"]
    @registry.define_alias("user.A", union([:list, a], [:list, b], [:int]), recursive: true)
    @registry.define_alias("user.B", union([:list, a], [:list, b], [:string]), recursive: true)
    tree = Encode::Read.new(@registry).read(8.times.reduce(1) { |value, _| [value] }, "recursive")
    error = assert_raises(TypeError) { Encode::Plan.new(@registry, budget: 100).plan(tree, a) }
    assert_includes error.message, "planning-step budget"
    error = assert_raises(TypeError) { encode([[1]], a) }
    assert_includes error.message, "fits more than one"
  end

  def test_leaves_fit_their_kind_any_open_slot_and_open_union_members
    @registry.define(Class.new, "user.ImageWrapper", {}, crossing: :media_image)
    image = Baml::Image.from_url("https://example.com/asset", mime_type: "image/png")
    [[:media, :image], [:media, :generic], [:class, "user.ImageWrapper", []],
     [:unknown], [:interface, "user.I"], union([:int], [:media, :image]), union([:int], [:unknown])].each do |slot|
      result = encode(image, slot)
      assert_nil result.value_type
      assert_equal :IMAGE, result.media_value.media
      assert_equal image.url, result.media_value.url
    end
    assert_raises(TypeError) { encode(image, [:media, :audio]) }
    assert_raises(TypeError) { encode(image, [:class, "user.ImageWrapper", [[:int]]]) }
    assert_equal "scan.pdf", encode(Baml::Pdf.from_file_content("/tmp/scan.pdf", "JVBERg==")).media_value.file_content.name
    assert_equal "YWJj", encode(Baml::Audio.from_base64("YWJj")).media_value.base64
    opaque = Class.new(Struct.new(:value))
    @registry.define(opaque, "user.Opaque", { "value" => [:value, [:int]] }, crossing: :opaque)
    error = assert_raises(TypeError) { encode(opaque.new(1)) }
    assert_includes error.message, "built only by BAML"
    api = Api.new
    handle = Baml::Handle.new(api, 41, :ADT_TAGGED_HEAP_HANDLE)
    scope = Baml::Bridge::EncodingScope.new
    [[:int], [:unknown], union([:int], [:string])].each do |slot|
      assert_equal 41, encode(handle, slot, scope: scope).handle.key
    end
    assert_equal [41, 41, 41], api.cloned
  ensure
    scope&.close
    handle&.close
  end

  def test_unions_rank_identity_over_natural_shape_over_conversion
    assert_equal :int_value, encode(5, union([:float], [:int])).value
    assert_equal :float_value, encode(5, union([:float], [:string])).value
    assert_equal :int_value, encode(5, union([:float], [:unknown])).value
    assert_equal :string_value, encode("red", union([:enum, "user.Color"], [:string])).value
    assert_equal :enum_value, encode(Color::Red, union([:unknown], [:enum, "user.Color"])).value
    list = encode([5], union([:unknown], [:list, [:float]]))
    assert_equal [:list, [:float]], Encode::Slot.from_wire(list.value_type)
    assert_equal 5.0, list.list_value.values.first.float_value
    assert_nil encode(nil, union([:int], [:null])).value
    assert_equal :string_value, encode("text", union([:int], union([:float], union([:null], [:string])))).value
  end

  def test_several_fits_collapse_when_identical_and_are_ambiguous_otherwise
    assert_nil encode(nil, union(union([:int], [:null]), union([:string], [:null]))).value
    assert_equal :int_value, encode(5, union([:literal, 5], [:int])).value
    natural = encode([1], union([:list, union([:int], [:string])], [:list, [:int]]))
    assert_equal [:list, [:int]], Encode::Slot.from_wire(natural.value_type)
    error = assert_raises(TypeError) { encode([], union([:list, [:int]], [:list, [:string]])) }
    assert_includes error.message, "fits more than one"
    assert Encode::Slot.equivalent?(union([:int], [:string]), union([:string], [:int]))
  end

  def test_distinct_mixed_scalar_lists_plan_in_linear_time
    scalars = [1, 1.5, "s", true, nil]
    subsets = (1...(1 << scalars.length)).map do |mask|
      scalars.each_index.select { |index| mask[index] == 1 }.map { |index| scalars[index] }
    end
    value = subsets.combination(3).first(4_000)
    tree = Encode::Read.new(@registry).read(value, "mixed")
    planned = Timeout.timeout(10) { Encode::Plan.new(@registry).plan(tree, [:unknown]) }
    assert_equal 4_000, planned.children.length
    assert_equal :union, planned.ty[1][0]
    assert_equal 4_000, planned.ty[1][1].length
  end

  def test_canonical_union_order_does_not_depend_on_array_sharing
    int = [:int]
    left = union([:map, int, int], [:map, int, [:string]])
    right = union([:map, [:int], [:string]], [:map, [:int], [:int]])
    assert Encode::Slot.equivalent?(left, right)
    assert_equal left, Encode::Slot.union([left, right])
  end

  def test_type_identity_recurses_through_every_composite_and_function_part
    left = union([:int], union([:string], [:int]))
    right = union([:string], [:int])
    wrap = ->(ty) { [:map, [:string], [:list, [:class, "user.Box", [ty]]]] }
    signature = ->(ty) { [:function, [["value", wrap.call(ty), false]], wrap.call(ty), ty] }
    a, b = signature.call(left), signature.call(right)
    assert Encode::Slot.equivalent?(a, b)
    assert_equal a, Encode::Slot.union([a, b])
    changed_name = signature.call(right)
    changed_name[1][0][0] = "other"
    refute Encode::Slot.equivalent?(a, changed_name)
    changed_mode = signature.call(right)
    changed_mode[1][0][2] = true
    refute Encode::Slot.equivalent?(a, changed_mode)
    refute Encode::Slot.equivalent?(a, [:function, [], wrap.call(right), right])
    refute Encode::Slot.equivalent?(a, [:function, b[1], [:int], right])
    refute Encode::Slot.equivalent?(a, [:function, b[1], b[2], [:never]])
  end

  def test_invalid_nonbinary_strings_are_refused_while_reading
    invalid = "\xff".b.force_encoding(Encoding::UTF_8)
    [invalid, { invalid => 1 }].each do |value|
      error = assert_raises(Encode::Refusal) { Encode::Read.new(@registry).read(value, "invalid") }
      assert_includes error.message, "invalid string"
    end
    assert_equal :string_value, encode("café").value
  end

  def test_unstatable_types_are_bridge_faults_and_still_type_errors_for_calls
    [[:other], [:handle], [:literal, 1.5]].each do |slot|
      assert_raises(Encode::Fault) { Encode::Slot.to_wire(slot) }
    end
    Protocol.define_function("user.unstatable", params: [["items", [:list, [:other]]]])
    assert_raises(TypeError) { Protocol.encode_call(1, "user.unstatable", { "items" => [] }) }
  end

  def test_open_slots_take_the_values_own_type_and_fill_holes_with_unknown
    assert_equal [:list, [:unknown]], type_of([])
    assert_equal [:map, [:string], [:unknown]], type_of({})
    assert_equal [:list, union([:int], [:string])], type_of([1, "a"])
    result = encode([[], [1]])
    assert_equal [:list, [:list, [:int]]], Encode::Slot.from_wire(result.value_type)
    assert_equal [:list, [:int]], Encode::Slot.from_wire(result.list_value.values.first.value_type)
    assert_equal [:list, [:list, [:list, [:int]]]], type_of([[[]], [[1]]])
    assert_equal [:list, [:int]], type_of([1], [:interface, "user.Anything"])
    mixed = [:list, union([:list, [:int]], [:list, [:string]])]
    assert_equal mixed, type_of([[1], ["a"]])
    assert_equal mixed, type_of([[], [1], ["a"]])
    assert_equal [:list, union([:map, [:string], [:int]], [:map, [:string], [:string]])],
                 type_of([{ "a" => 1 }, { "b" => "text" }])
  end

  def test_tuples_fill_by_position_and_keep_their_carried_type
    pair = [:tuple, [[:int], [:string]]]
    result = encode([1, "a"], pair)
    assert_equal pair, Encode::Slot.from_wire(result.value_type)
    assert_equal [1, "a"], result.list_value.values.map { |item| item.int_value.nonzero? || item.string_value }
    assert_equal [:tuple, [[:float], [:string]]], type_of([1, "a"], [:tuple, [[:float], [:string]]])
    assert_raises(Encode::Refusal) { encode([1], pair) }
    assert_raises(Encode::Refusal) { encode([1, "a", 2], pair) }
    assert_raises(Encode::Refusal) { encode(["a", 1], pair) }
    # A tuple arm of the right length wins over a list arm that also fits.
    assert_equal [:tuple, [[:int], [:int]]], type_of([1, 2], union([:tuple, [[:int], [:int]]], [:list, [:int]]))
    assert_equal [:list, [:int]], type_of([1, 2, 3], union([:tuple, [[:int], [:int]]], [:list, [:int]]))
    # Only an Array BAML returned as a tuple goes back as one where any value fits.
    assert_equal [:list, union([:int], [:bool])], type_of([1, true])
    carried = [:tuple, [union([:int], [:string]), [:bool]]]
    decoded = Protocol.decode_value(Wire::BamlOutboundValue.new(tuple_value: {
      items: [{ int_value: 1 }, { bool_value: true }], tuple_type: Encode::Slot.to_wire(carried)
    }))
    assert_equal [1, true], decoded
    assert_predicate decoded, :frozen?
    assert_equal carried, type_of(decoded)
  end

  def test_realized_containers_state_the_slot_not_the_narrower_elements
    slot = [:list, union([:int], [:string])]
    assert_equal slot, type_of([1, 2], slot)
    assert_equal [:list, [:float]], type_of([], [:list, [:float]])
    map = encode({ "a" => 3 }, [:map, [:string], [:float]])
    assert_equal [:map, [:string], [:float]], Encode::Slot.from_wire(map.value_type)
    assert_equal 3.0, map.map_value.entries.first.value.float_value
  end

  def test_fixed_class_arguments_drive_fields_and_optional_fields_are_present
    result = encode(Box.new(value: 3), [:class, "user.Box", [[:float]]])
    assert_equal [:class, "user.Box", [[:float]]], Encode::Slot.from_wire(result.value_type)
    assert_equal %w[value note], result.class_value.fields.map(&:string_key)
    assert_equal 3.0, result.class_value.fields.first.value.float_value
    assert_nil result.class_value.fields.last.value.value
    assert_raises(TypeError) { encode({ "value" => 3 }, [:class, "user.Box", [[:int]]]) }
  end

  def test_map_keys_are_strings_and_errors_carry_the_entry
    [1, true, :symbol, Color::Red].each do |key|
      error = assert_raises(TypeError) { encode({ key => 1 }) }
      assert_includes error.message, "argument[key]"
      assert_includes error.message, "map keys must be string"
    end
    error = assert_raises(TypeError) { encode({ "bad" => "not int" }, [:map, [:string], [:int]]) }
    assert_includes error.message, 'argument["bad"]'
  end

  def test_enum_keyed_maps_reject_both_enum_members_and_their_spellings
    # The shared bridge only accepts string keys, even when BAML declares an enum key.
    slot = [:map, [:enum, "user.Color"], [:int]]
    [Color::Red, "red"].each do |key|
      error = assert_raises(TypeError) { encode({ key => 1 }, slot) }
      assert_includes error.message, "map keys must be string"
    end
  end

  def test_outbound_map_keys_keep_their_existing_decode_types
    [["7", [:int], 7], ["18446744073709551616", [:bigint], 2**64],
     ["true", [:bool], true], ["false", [:literal, false], false],
     ["42", [:literal, :bigint, 42], 42], ["text", [:literal, "text"], "text"]].each do |key, ty, expected|
      assert_equal expected, Protocol.decode_map_key(key, Encode::Slot.to_wire(ty))
    end
  end

  def test_a_value_the_wire_cannot_carry_is_refused_before_anything_is_created
    api = Api.new
    handle = Baml::Handle.new(api, 41, :ADT_TAGGED_HEAP_HANDLE)
    scope = Baml::Bridge::EncodingScope.new
    nested = 34.times.reduce(handle) { |value, _| { "nested" => value } }
    error = assert_raises(TypeError) { encode(nested, scope: scope) }
    assert_includes error.message, "nested too deeply"
    assert_empty api.cloned
    assert_raises(TypeError) { encode([handle], union([:list, [:int]], [:list, [:string]]), scope: scope) }
    assert_empty api.cloned
    result = encode([1, handle], scope: scope)
    assert_equal [:list, [:unknown]], Encode::Slot.from_wire(result.value_type)
    assert_equal [41], api.cloned
    cyclic = []
    cyclic << cyclic
    assert_raises(TypeError) { encode(cyclic) }
    handle.close
  ensure
    scope&.close
  end

  def test_an_endless_container_is_refused_at_the_node_budget
    endless = Class.new(Array) do
      def each
        loop { yield 1 }
      end
    end.new
    reader = Encode::Read.new(@registry, budget: 16)
    error = assert_raises(TypeError) { reader.read(endless, "endless") }
    assert_includes error.message, "node budget"
    assert_equal 1 << 20, Encode::Read::NODE_BUDGET
    reader = Encode::Read.new(@registry, budget: 2)
    reader.read(1, "first")
    assert_raises(TypeError) { reader.read([1], "second") }
  end

  def test_planning_trials_share_one_budget_even_for_recursive_class_unions
    left = Class.new(Struct.new(:child))
    right = Class.new(Struct.new(:child))
    a = [:class, "user.Left", [[:int]]]
    b = [:class, "user.Left", [[:unknown]]]
    c = [:class, "user.Right", [[:int]]]
    d = [:class, "user.Right", [[:unknown]]]
    @registry.define(left, "user.Left", { "child" => [:child, union([:null], c, d)] })
    @registry.define(right, "user.Right", { "child" => [:child, union([:null], a, b)] })
    value = 8.times.reduce(nil) { |child, index| (index.even? ? right : left).new(child) }
    tree = Encode::Read.new(@registry).read(value, "recursive")
    error = assert_raises(TypeError) { Encode::Plan.new(@registry, budget: 100).plan(tree, union(a, b)) }
    assert_includes error.message, "planning-step budget"
    assert_equal 1 << 20, Encode::Plan::STEP_BUDGET
    assert_raises(TypeError) { encode(1, [:alias, "unsupported.cycle"]) }
  end

  def test_reading_happens_once_and_host_exceptions_are_not_reclassified
    reads = 0
    type = Class.new do
      define_method(:value) { reads += 1; 1 }
    end
    @registry.define(type, "user.ReadOnce", { "value" => [:value, [:param, 0, "T"]] })
    slot = union([:class, "user.ReadOnce", [[:int]]], [:class, "user.ReadOnce", [[:string]]])
    assert_equal :class_value, encode(type.new, slot).value
    assert_equal 1, reads
    type.define_method(:value) { raise "getter failed" }
    error = assert_raises(RuntimeError) { encode(type.new, slot) }
    assert_equal "getter failed", error.message
  end

  def test_encode_call_plans_and_checks_every_argument_before_cloning
    api = Api.new
    handle = Baml::Handle.new(api, 41, :ADT_TAGGED_HEAP_HANDLE)
    scope = Baml::Bridge::EncodingScope.new
    Protocol.define_function("user.encode_test", params: [["bad", [:int]], ["value", [:float]]])
    error = assert_raises(TypeError) do
      Protocol.encode_call(1, "user.encode_test", { "handle" => handle, "bad" => "wrong" }, scope: scope)
    end
    assert_match(/\Auser.encode_test: bad:/, error.message)
    assert_empty api.cloned
    nested = 34.times.reduce(1) { |value, _| { "nested" => value } }
    assert_raises(TypeError) do
      Protocol.encode_call(1, "user.encode_test", { "handle" => handle, "deep" => nested }, scope: scope)
    end
    assert_empty api.cloned
    args = Wire::CallFunctionArgs.decode(Protocol.encode_call(2, "user.encode_test", { "value" => 5, "handle" => handle }, scope: scope))
    assert_equal 5.0, args.kwargs.first.value.float_value
    assert_equal [41], api.cloned
    scope.close
    assert_equal [41], api.released
    handle.close
  end

  def test_unset_arguments_are_omitted_before_reading_and_nil_is_explicit
    Protocol.define_function("user.encode_defaults", params: [["omitted", [:int]], ["explicit", [:union, [[:int], [:null]]]]])
    args = Wire::CallFunctionArgs.decode(Protocol.encode_call(1, "user.encode_defaults", {
      "omitted" => Baml::UNSET, "explicit" => nil, "undeclared" => Baml::UNSET
    }))
    assert_equal ["explicit"], args.kwargs.map(&:string_key)
    assert_nil args.kwargs.first.value.value
  end

  def test_invocation_cancel_uses_the_walker_and_keeps_the_class_check
    token_type = Class.new(Struct.new(:handle))
    Protocol.define_class("baml.spawn.CancelToken", token_type, fields: { "handle" => [:handle, [:other]] })
    api = Api.new
    handle = Baml::Handle.new(api, 41, :ADT_TAGGED_HEAP_HANDLE)
    scope = Baml::Bridge::EncodingScope.new
    invocation = Protocol.encode_invocation(1, Baml::Options.new(cancel: token_type.new(handle)), api, scope: scope)
    assert_equal [:class, "baml.spawn.CancelToken", []], Encode::Slot.from_wire(invocation.cancel.value_type)
    assert_equal 41, invocation.cancel.class_value.fields.first.value.handle.key
    assert_equal [41], api.cloned
    error = assert_raises(TypeError) do
      Protocol.encode_invocation(1, Baml::Options.new(cancel: handle), api, scope: scope)
    end
    assert_includes error.message, "cancel must be a generated baml.spawn.CancelToken"
    error = assert_raises(TypeError) do
      Protocol.encode_invocation(1, Baml::Options.new(cancel: token_type.new(Object.new)), api, scope: scope)
    end
    assert_includes error.message, "_baml.cancel.handle"
    assert_equal [41], api.cloned
    scope.close
    assert_equal [41], api.released
  ensure
    scope&.close
    handle&.close
  end

  def test_complete_host_call_uses_the_abi5_signature
    native = Baml::Bridge.const_get(:Native, false)
    received = []
    callback = FFI::Function.new(:void, %i[uint32 pointer size_t]) do |id, pointer, length|
      received << [id, length.zero? ? "".b : pointer.read_bytes(length)]
    end
    table = native::ApiV1.new
    table[:complete_host_call] = callback
    api = native::Api.allocate
    api.instance_variable_set(:@owner_pid, Process.pid)
    return_type, parameter_types, options = native::FUNCTION_SIGNATURES.fetch(:complete_host_call)
    function = FFI::Function.new(return_type, parameter_types, table[:complete_host_call], **(options || {}))
    api.instance_variable_set(:@functions, { complete_host_call: function })
    completion = Wire::HostCallCompletion.encode(Wire::HostCallCompletion.new(returned: { int_value: 5 }))
    api.complete_host_call(7, completion)
    api.complete_host_call(8, "".b)
    assert_equal [[7, completion], [8, "".b]], received
  end

  def test_type_descriptors_round_trip_and_refuse_nonstatic_heads
    slots = [[:null], [:never], [:unknown], [:enum, "user.Color"], [:interface, "user.I"],
             [:bigint], [:bytes], [:media, :image], [:media, :generic], [:literal, :bigint, 42],
             [:enum_variant, "user.Color", "red"], [:alias, "user.Rec"],
             [:literal, 3], [:literal, true], [:literal, "x"], [:class, "user.Box", [[:int]]],
             [:map, [:string], [:list, union([:int], [:null])]]]
    slots.each { |slot| assert_equal slot, Encode::Slot.from_wire(Encode::Slot.to_wire(slot)) }
    %i[class_ty enum interface enum_variant type_alias].each do |kind|
      klass = Wire.const_get({ class_ty: :BamlTyClass, enum: :BamlTyEnum, interface: :BamlTyInterface,
                              enum_variant: :BamlTyEnumVariant, type_alias: :BamlTyTypeAlias }.fetch(kind))
      [:live, :anonymous_label].each do |head|
        ty = Wire::BamlTy.new(**{ kind => klass.new(**{ head => head == :live ? 41 : "display" }) })
        assert_equal [:other], Encode::Slot.from_wire(ty)
        assert_raises(TypeError) { Encode::Slot.to_wire(Encode::Slot.from_wire(ty)) }
      end
    end
  end

  def test_wire_depth_counts_statements_entries_and_the_argument_envelope
    assert_equal 0, Encode::Slot.wire_depth(encode(1))
    assert_equal 4, Encode::Slot.wire_depth(encode([], [:list, [:int]]))
    assert_equal 4, Encode::Slot.wire_depth(encode({ "x" => 1 }))
    assert_equal 1, Encode::Slot.wire_depth(encode(Color::Red))
    nested = 48.times.reduce(1) { |value, _| [value] }
    assert_equal 98, Encode::Slot.wire_depth(encode(nested))
    assert_raises(TypeError) { encode([nested]) }
  end

  private

  def union(*members)
    [:union, members]
  end

  def encode(value, slot = [:unknown], scope: nil)
    tree = Encode::Read.new(@registry).read(value, "argument")
    plan = Encode::Plan.new(@registry).plan(tree, slot)
    Encode::Commit.check_depth!(Encode::Commit.depth(plan), "argument")
    result = Encode::Commit.commit(plan, scope: scope)
    assert_equal Encode::Commit.depth(plan), Encode::Slot.wire_depth(result)
    result
  end

  def type_of(value, slot = [:unknown])
    Encode::Slot.from_wire(encode(value, slot).value_type)
  end
end
