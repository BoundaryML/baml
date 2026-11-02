# frozen_string_literal: true

module Baml
  module Bridge
    module Encode
      # carried: the tuple type BAML gave an Array it returned, if any.
      # original: the object as the caller passed it, before reading copied or
      # converted it, for a slot that sends the object itself.
      Tree = Struct.new(:kind, :value, :name, :children, :path, :type_args, :carried, :original, keyword_init: true)

      # Only reading runs host code. All arguments share one budget, charged
      # while pulling children, never trusting a host-reported collection size.
      class Read
        MAX_DEPTH = 50
        NODE_BUDGET = 1 << 20

        def initialize(registry, budget: NODE_BUDGET)
          @registry = registry
          @remaining = budget
        end

        def read(value, path, depth = 1, slot: nil)
          raise Fault, "#{path}: nested too deeply" if depth > MAX_DEPTH
          raise Fault, "#{path}: value exceeds the node budget" if @remaining.zero?

          @remaining -= 1
          # BAML only receives a key to a direct host value. Its contents can be cyclic.
          slot = Slot.follow_aliases(slot, @registry) if slot&.first == :alias
          if slot&.first == :host_value && !value.nil?
            return Tree.new(kind: :host_object, value: value, original: value, path: path)
          end

          original = value
          name, fields = @registry.encoding_type(value.class)
          children = nil
          carried = nil
          type_args = []
          kind = if value.nil?
                   :null
                 elsif value.is_a?(::Baml::Handle)
                   :handle
                 elsif value.is_a?(::Baml::Opaque)
                   type_args = ::Baml::Types.instance_args(value)
                   value = value.__baml_handle
                   :handle
                 elsif value.is_a?(::Baml::Media)
                   name = { ::Baml::Image => :image, ::Baml::Audio => :audio, ::Baml::Video => :video, ::Baml::Pdf => :pdf }
                     .fetch(value.class) { raise Refusal, "#{path}: cannot encode media kind #{value.class}" }
                   :media
                 elsif name && !fields
                   value = value.serialize.dup.freeze
                   :enum
                 elsif name
                   unless @registry.class_crossing(name) == :fields
                     raise Refusal, "#{path}: #{name} is built only by BAML; pass the instance you received"
                   end
                   type_args = ::Baml::Types.instance_args(value)
                   children = fields.map do |wire, (ruby, _descriptor)|
                     [wire, read(value.public_send(ruby), "#{path}.#{wire}", depth + 1)]
                   end
                   :class
                 elsif (scalar = Rules.kind(value)) != :other
                   scalar
                 elsif value.is_a?(Array)
                   carried = Protocol.tuple_type(value)
                   children = []
                   value.each_with_index { |item, index| children << read(item, "#{path}[#{index}]", depth + 1) }
                   :list
                 elsif value.is_a?(Hash)
                   children = []
                   value.each do |key, item|
                     key_tree = read(key, "#{path}[key]", depth + 1)
                     entry_path = "#{path}[#{key.is_a?(String) ? key.inspect : 'entry'}]"
                     children << [key_tree, read(item, entry_path, depth + 1)]
                   end
                   :map
                 elsif value.respond_to?(:call)
                   # A callable stays a callable even after it was once sent opaquely.
                   :callable
                 elsif HostValues.opaque?(value)
                   :host_object
                 else
                   :other
                 end
          if value.is_a?(String)
            unless value.encoding == Encoding::BINARY || value.valid_encoding?
              raise Refusal, "#{path}: cannot encode an invalid string"
            end
            value = value.dup.freeze
          end
          Tree.new(kind: kind, value: value, name: name, children: children, path: path, type_args: type_args,
                   carried: carried, original: original)
        end
      end
    end
  end
end
