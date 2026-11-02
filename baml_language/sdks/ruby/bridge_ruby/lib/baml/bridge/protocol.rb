# frozen_string_literal: true

require "baml_bridge/cffi/v1/baml_inbound_pb"
require "baml_bridge/cffi/v1/baml_outbound_pb"
require_relative "../media"
require_relative "encode/slot"
require_relative "encode/rules"
require_relative "encode/read"
require_relative "encode/plan"
require_relative "encode/commit"

module Baml
  module Bridge
    module Protocol
      Wire = ::BamlBridge::Cffi::V1
      # Each wire occurrence owns a reference, even when several share a key.
      # Wait transfers those references to wrappers; an abandoned or failed
      # decode releases the rest without retaining the captured result itself.
      class Result
        attr_reader :message, :host_values

        def initialize(message, value, api)
          @message = message
          @host_values = {}
          @keys = []
          Protocol.visit_handles(value) do |handle|
            if %i[HOST_VALUE_CALLABLE HOST_VALUE_OPAQUE].include?(handle.handle_type)
              # The engine pins its references to a host key until the host
              # releases the result that carried it.
              @keys << handle.pin unless handle.pin.zero?
            else
              @keys << handle.key
            end
          end
          @cleanup = self.class.finalizer(api, @keys, Process.pid)
          ObjectSpace.define_finalizer(self, @cleanup)
          Protocol.visit_handles(value) do |handle|
            if %i[HOST_VALUE_CALLABLE HOST_VALUE_OPAQUE].include?(handle.handle_type)
              @host_values[handle.key] = HostValues.fetch(handle.key)
            end
          end
          @host_values.freeze
        rescue Exception # rubocop:disable Lint/RescueException -- release the inventory if pinning fails
          close
          raise
        end

        def self.finalizer(api, keys, owner_pid)
          proc do
            if Process.pid == owner_pid
              until keys.empty?
                key = keys.pop
                begin
                  api.handle_release(key)
                rescue StandardError
                  # Cleanup cannot replace the result's decoding error.
                end
              end
            end
          end
        end

        def adopt(key)
          Thread.handle_interrupt(Object => :never) do
            index = @keys.index(key) or raise Error, "BAML result handle #{key} was already adopted"
            owner = yield
            @keys.delete_at(index)
            owner
          end
        end

        def close
          @cleanup&.call
        end
      end
      @types = {}
      @names = {}
      @fields = {}
      @functions = {}
      @function_type_params = {}
      @class_type_params = {}
      @enums = {}
      @aliases = {}
      @normalized_aliases = {}
      @alias_mutex = Mutex.new
      @alias_generation = 0
      @crossings = {}
      module_function

      TUPLE_TYPE = :@__baml_tuple_type

      # Ruby has no tuple type. A tuple arrives as a frozen Array that keeps the
      # tuple type BAML gave it, so passing it back keeps it a tuple.
      def tuple(items, type)
        items.instance_variable_set(TUPLE_TYPE, type.freeze)
        items.freeze
      end

      def tuple_type(array)
        array.instance_variable_get(TUPLE_TYPE)
      end

      # The generator owns Ruby naming, including renamed fields. No constant
      # lookup or naming conversion happens while decoding untrusted wire data.
      def define_class(name, type, fields:, crossing: :fields, type_params: [])
        ::Baml::Types.register(type, name, type_params.length)
        @class_type_params[name] = type_params.freeze
        @types[name] = type
        @names[type] = name
        @crossings[name] = crossing
        @fields[type] = fields.transform_values { |ruby, descriptor| [ruby, descriptor].freeze }.freeze
      end

      def class_crossing(name)
        @crossings.fetch(name, :fields)
      end

      def define_enum(name, type)
        ::Baml::Types.register(type, name)
        @types[name] = type
        @names[type] = name
        @fields[type] = nil
        @enums[name] = type.values.map(&:serialize).freeze
      end

      def define_alias(name, descriptor, recursive: false)
        @alias_mutex.synchronize do
          @aliases[name] = [descriptor, recursive].freeze
          @alias_generation += 1
          @normalized_aliases.clear
        end
      end

      def normalized_alias(name)
        definition, generation = @alias_mutex.synchronize do
          return @normalized_aliases[name] if @normalized_aliases.key?(name)

          [@aliases[name], @alias_generation]
        end
        value = yield definition
        @alias_mutex.synchronize do
          @normalized_aliases[name] = value if generation == @alias_generation
        end
        value
      end

      def alias_definition(name)
        @alias_mutex.synchronize { @aliases[name] }
      end

      def class_type_params(name)
        @class_type_params.fetch(name)
      end

      def define_function(name, params:, class_type_params: [], type_params: [])
        @functions[name] = params.to_h.freeze
        @function_type_params[name] = [class_type_params.freeze, type_params.freeze].freeze
      end

      def registered_type(name)
        @types.fetch(name) do
          raise UnsupportedTypeError, "BAML type #{name.inspect} is not registered"
        end
      end

      def encoding_type(type)
        [@names[type], @fields[type]]
      end

      def encoding_fields(name)
        @fields.fetch(registered_type(name))
      end

      def enum_values(name)
        @enums.fetch(name)
      end

      def encode_invocation(call_id, options, api, scope: nil)
        invocation = Wire::InvocationOptions.new(inherited_state: Thread.current[:baml_invocation_state] || 0)
        return invocation unless options

        unless options.timeout_ms.nil?
          deadline = api.invocation_clock_ns(call_id) + options.timeout_ms * 1_000_000
          raise ArgumentError, "timeout deadline exceeds the runtime clock range" if deadline > 0xffff_ffff_ffff_ffff

          invocation.deadline_ns = deadline
        end
        unless options.cancel.nil?
          unless @names[options.cancel.class] == "baml.spawn.CancelToken"
            raise TypeError, "cancel must be a generated baml.spawn.CancelToken"
          end
          path = "_baml.cancel"
          tree = Encode::Read.new(self).read(options.cancel, path)
          plan = Encode::Plan.new(self).plan(tree, [:unknown])
          Encode::Commit.check_depth!(Encode::Commit.depth(plan), path)
          invocation.cancel = Encode::Commit.commit(plan, scope: scope)
          Encode::Commit.check_depth!(Encode::Slot.wire_depth(invocation.cancel), path)
        end
        invocation
      end

      def prepare_type_args(function_name, arguments, types)
        unless types.nil? || types.is_a?(Hash)
          raise TypeError, "_types must be a Hash of Symbol names to BAML type tokens"
        end
        class_params, method_params = @function_type_params.fetch(function_name, [[], []])
        types ||= {}
        types.each_key do |name|
          unless name.is_a?(Symbol) && method_params.include?(name.to_s)
            raise TypeError, "unknown type binding #{name.inspect} for #{function_name}; expected #{method_params.inspect}"
          end
        end
        explicit = method_params.filter_map do |name|
          [name, ::Baml::Types.token(types[name.to_sym])] if types.key?(name.to_sym)
        end
        receiver_args = arguments.key?("self") ? ::Baml::Types.instance_args(arguments["self"]) : []
        if !explicit.empty? && !class_params.empty? && receiver_args.empty?
          raise TypeError, "_types on a generic method requires a parameterized receiver; use Baml.bind_types(receiver, ...)"
        end
        unless receiver_args.empty?
          ::Baml::Types.check_arity("#{function_name} receiver", class_params.length, receiver_args.length)
        end
        inherited = receiver_args.each_with_index.map { |type, index| [class_params.fetch(index), type] }
        (inherited + explicit).map do |name, type|
          Wire::BamlTyArg.new(type_var: name, type_value: Encode::Slot.to_wire(type))
        end
      end

      def encode_call(call_id, function_name, arguments, scope: nil, invocation: Wire::InvocationOptions.new, type_args: [])
        hints = function_name.is_a?(::Baml::Closure) ? function_name.parameter_descriptors : @functions.fetch(function_name, {})
        bindings = type_args.to_h { |arg| [arg.type_var, Encode::Slot.from_wire(arg.type_value)] }
        reader = Encode::Read.new(self)
        planner = Encode::Plan.new(self)
        trees = arguments.filter_map do |name, value|
          next if value.equal?(::Baml::UNSET)

          slot = Encode::Slot.substitute(hints.fetch(name, [:unknown]), bindings, indexed: false)
          [name, reader.read(value, name, slot: slot), slot]
        end
        plans = trees.map do |name, tree, slot|
          [name, planner.plan_root(tree, slot)]
        end
        plans.each { |name, plan| Encode::Commit.check_depth!(Encode::Commit.depth(plan), name) }
        target = if function_name.is_a?(::Baml::Closure)
                   { function_handle: function_name.clone_for_wire(scope, borrowed: true)[0] }
                 else
                   { function_name: function_name }
                 end
        kwargs = plans.map do |name, plan|
          value = Encode::Commit.commit(plan, scope: scope)
          Encode::Commit.check_depth!(Encode::Slot.wire_depth(value), name)
          Wire::InboundMapEntry.new(string_key: name, value: value)
        end
        Wire::CallFunctionArgs.encode(Wire::CallFunctionArgs.new(
          call_id: call_id, **target, kwargs: kwargs, type_args: type_args,
          invocation: invocation
        ))
      rescue Encode::Refusal => error
        raise error.class, "#{function_name}: #{error.message}"
      end

      # Outbound host keys are borrowed. Pin their Ruby owners before returning
      # from the native callback: engine GC may release them before Call#wait.
      def capture_result(bytes, api = nil)
        message = Wire::BamlOutboundResult.decode(bytes)
        if message.result == :panic && message.panic.is_exit_panic
          exit_process(message.panic.exit_code)
        end
        value = case message.result
                when :ok then message.ok
                when :error then message.error.value
                when :panic then message.panic.value
                end
        Result.new(message, value, api)
      end

      def visit_handles(value, &block)
        return unless value

        case value.value
        when :handle_value
          block.call(value.handle_value)
        when :class_value
          value.class_value.fields.each { |field| visit_handles(field.value, &block) }
        when :list_value
          value.list_value.items.each { |item| visit_handles(item, &block) }
        when :tuple_value
          value.tuple_value.items.each { |item| visit_handles(item, &block) }
        when :map_value
          value.map_value.entries.each { |entry| visit_handles(entry.value, &block) }
        when :union_variant_value
          visit_handles(value.union_variant_value.value, &block)
        when :ty_value
          visit_type_handles(value.ty_value, &block)
        end
      end

      def visit_type_handles(type, &block)
        if type.respond_to?(:head) && type.head == :live
          block.call(Wire::BamlHandle.new(key: type.live, handle_type: :ADT_TAGGED_HEAP_HANDLE))
        end
        Encode::Slot.each_message(type) { |child| visit_type_handles(child, &block) }
      end

      def exit_process(code)
        [$stdout, $stderr, STDOUT, STDERR].uniq(&:object_id).each do |output|
          begin
            output.flush
          rescue StandardError
            # A broken output must not prevent the requested process exit.
          end
        end
        Kernel.exit!(code)
      end

      def decode_result(bytes, api = nil)
        captured = bytes.is_a?(Result) ? bytes : capture_result(bytes, api)
        result = captured.message
        owners = { host_values: captured.host_values, handles: captured }
        case result.result
        when :ok
          decode_value(result.ok, api, **owners)
        when :error
          raise_failure(::Baml::Error, result.error.value, api, trace: result.error.trace.to_a, **owners)
        when :panic
          return exit_process(result.panic.exit_code) if result.panic.is_exit_panic

          raise_failure(::Baml::Panic, result.panic.value, api, trace: result.panic.trace.to_a, **owners)
        else
          raise Error, "BAML returned an empty result envelope"
        end
      ensure
        captured&.close
      end

      def decode_media(media)
        type = { IMAGE: ::Baml::Image, AUDIO: ::Baml::Audio, VIDEO: ::Baml::Video, PDF: ::Baml::Pdf }[media.media]
        raise UnsupportedTypeError, "BAML media kind #{media.media} is not supported" unless type

        mime = media.has_mime_type? ? media.mime_type : nil
        case media.value
        when :url then type.from_url(media.url, mime_type: mime)
        when :base64 then type.from_base64(media.base64, mime_type: mime)
        when :file_content
          type.from_file_content(media.file_content.name, media.file_content.base64, mime_type: mime)
        else raise Error, "BAML returned media with no content"
        end
      end

      # Error payloads can mention classes deliberately omitted by the generator.
      # Inspect before decoding, so a fallback never adopts a handle twice.
      def unregistered_class?(value)
        return false unless value

        case value.value
        when :class_value
          !@types.key?(value.class_value.name) || value.class_value.fields.any? { |field| unregistered_class?(field.value) }
        when :list_value
          value.list_value.items.any? { |item| unregistered_class?(item) }
        when :tuple_value
          value.tuple_value.items.any? { |item| unregistered_class?(item) }
        when :map_value
          value.map_value.entries.any? { |entry| unregistered_class?(entry.value) }
        when :union_variant_value
          unregistered_class?(value.union_variant_value.value)
        else false
        end
      end

      def decode_value(value, api = nil, host_values: nil, handles: nil, as_proc: false, error_payload: false)
        raise Error, "BAML returned an empty value" unless value

        case value.value
        when :string_value, :int_value, :float_value, :bool_value
          value.public_send(value.value)
        when :uint8array_value
          value.uint8array_value.b
        when :bigint_value
          Integer(value.bigint_value, 16)
        when :media_value
          decode_media(value.media_value)
        when :handle_value
          handle = value.handle_value
          klass = case handle.handle_type
                  when :HOST_VALUE_CALLABLE, :HOST_VALUE_OPAQUE
                    owner = host_values ? host_values.fetch(handle.key) : HostValues.fetch(handle.key)
                    if as_proc && handle.handle_type == :HOST_VALUE_CALLABLE && !owner.is_a?(Proc)
                      return owner.method(:call).to_proc
                    end
                    return owner
                  when :FUNCTION_REF then ::Baml::Closure
                  when :ADT_FUNCTION_SPEC then ::Baml::FunctionSpec
                  when :ADT_TAGGED_HEAP_HANDLE
                    handle.ty&.class_ty&.name == "ai.stream.Stream" ? ::Baml::Stream : ::Baml::Handle
                  else ::Baml::Handle
                  end
          build = lambda do
            if klass == ::Baml::Closure
              next klass.new(api, handle.key, handle.handle_type, handle.ty&.function)
            end

            # An opaque instance names its generated class, with its type
            # arguments; others stay plain handles. Check everything that can
            # fail before a Handle takes ownership of the key.
            name = handle.ty&.class_ty&.name
            opaque = name && class_crossing(name) == :opaque
            if opaque
              type = registered_type(name)
              args = handle.ty.class_ty.type_args.map { |arg| Encode::Slot.from_wire(arg) }
              ::Baml::Types.check_arity(type, class_type_params(name).length, args.length) unless args.empty?
            end
            owner = klass.new(api, handle.key, handle.handle_type)
            next owner unless opaque

            instance = type.__baml_wrap(owner)
            args.empty? ? instance : ::Baml::Types.bind(instance, *args)
          end
          handles ? handles.adopt(handle.key, &build) : build.call
        when nil, :null_value
          # V1 currently emits an absent oneof for null.
          nil
        when :class_value
          object = value.class_value
          if error_payload && unregistered_class?(value)
            return object.fields.to_h do |field|
              [field.key, decode_value(field.value, api, host_values: host_values, handles: handles, as_proc: true, error_payload: true)]
            end.freeze
          end
          type = registered_type(object.name)
          fields = @fields.fetch(type)
          decoded = object.fields.to_h { |field| [fields.fetch(field.key)[0], decode_value(field.value, api, host_values: host_values, handles: handles, as_proc: true, error_payload: error_payload)] }
          instance = type.new(**decoded)
          unless object.type_args.empty?
            ::Baml::Types.bind(instance, *object.type_args.map { |arg| Encode::Slot.from_wire(arg) })
          end
          instance
        when :enum_value
          enum = value.enum_value
          if enum.is_dynamic
            raise UnsupportedTypeError, "BAML dynamic enum #{enum.name} is not yet supported"
          end
          registered_type(enum.name).deserialize(enum.value)
        when :list_value
          value.list_value.items.map { |item| decode_value(item, api, host_values: host_values, handles: handles, as_proc: as_proc, error_payload: error_payload) }
        when :tuple_value
          tuple = value.tuple_value
          tuple(tuple.items.map { |item| decode_value(item, api, host_values: host_values, handles: handles, as_proc: as_proc, error_payload: error_payload) }, Encode::Slot.from_wire(tuple.tuple_type))
        when :map_value
          map = value.map_value
          map.entries.to_h { |entry| [decode_map_key(entry.key, map.key_type), decode_value(entry.value, api, host_values: host_values, handles: handles, as_proc: as_proc, error_payload: error_payload)] }
        when :union_variant_value
          decode_value(value.union_variant_value.value, api, host_values: host_values, handles: handles, as_proc: as_proc, error_payload: error_payload)
        when :literal_value
          literal = value.literal_value
          case literal.literal
          when :string_value, :int_value, :bool_value
            literal.public_send(literal.literal)
          when :float_value
            Float(literal.float_value)
          when :bigint_value
            Integer(literal.bigint_value, 16)
          else
            raise UnsupportedTypeError, "BAML literal kind #{literal.literal.inspect} is not yet supported"
          end
        else
          raise UnsupportedTypeError, "BAML result kind #{value.value} is not yet supported"
        end
      end

      def decode_map_key(key, type)
        case type&.ty
        when :enum
          registered_type(type.enum.name).deserialize(key)
        when :enum_variant
          registered_type(type.enum_variant.name).deserialize(key)
        when :union, :type_alias, :never
          # Compiler map keys (including aliases and literal unions) denote strings.
          key
        when :primitive
          case type.primitive.kind
          when :BAML_TY_PRIMITIVE_STRING then key
          when :BAML_TY_PRIMITIVE_INT, :BAML_TY_PRIMITIVE_BIGINT then Integer(key, 10)
          when :BAML_TY_PRIMITIVE_BOOL then decode_bool_key(key)
          else
            raise UnsupportedTypeError, "BAML map key type #{type.primitive.kind} is not yet supported"
          end
        when :literal
          case type.literal.literal
          when :string_value then key
          when :int_value, :bigint_value then Integer(key, 10)
          when :bool_value then decode_bool_key(key)
          else
            raise UnsupportedTypeError, "BAML map key literal #{type.literal.literal} is not yet supported"
          end
        else
          raise UnsupportedTypeError, "BAML map key type #{type&.ty.inspect} is not yet supported"
        end
      end

      def decode_bool_key(key)
        return true if key == "true"
        return false if key == "false"

        raise Error, "BAML returned an invalid bool map key #{key.inspect}"
      end

      def raise_failure(error_class, value, api = nil, trace: [], host_values: nil, handles: nil)
        while value&.value == :union_variant_value
          value = value.union_variant_value.value
        end
        if value&.value == :class_value && value.class_value.name == "baml.errors.HostCallable"
          handle = value.class_value.fields.find { |field| field.key == "_handle" }&.value
          original = decode_value(handle, api, host_values: host_values, handles: handles) if handle
          raise original if original.is_a?(Exception)
        end
        name = if value&.value == :class_value
                 value.class_value.name
               elsif value&.value == :enum_value
                 value.enum_value.name
               else
                 kind = value&.value == :literal_value ? value.literal_value.literal : (value&.value || :null_value)
                 kind.to_s.delete_suffix("_value")
               end
        if error_class == ::Baml::Error && name == "baml.errors.TypeMismatch"
          message = value.class_value.fields.find { |field| field.key == "message" }&.value
          error = TypeError.new(message ? decode_value(message, api, host_values: host_values, handles: handles).to_s : name)
        else
          error_class = ::Baml::CancelledError if error_class == ::Baml::Panic && name == "baml.panics.Cancelled"
          error = error_class.new(decode_value(value, api, host_values: host_values, handles: handles, error_payload: true), type_name: name, baml_trace: trace)
        end
        # Ruby backtraces use path:line:in `function`, while the wire uses
        # Python's frame format. Keep the original lines on #baml_trace.
        frames = trace.reverse.map do |frame|
          frame.sub(/\AFile "([^"]*)", line (\d+), in (.*)\z/, '\1:\2:in `\3\'')
        end
        error.set_backtrace(frames + caller)
        raise error
      end

      def release_outbound_references(value, api)
        visit_handles(value) do |handle|
          if %i[HOST_VALUE_CALLABLE HOST_VALUE_OPAQUE].include?(handle.handle_type)
            api.handle_release(handle.pin) unless handle.pin.zero?
          else
            api.handle_release(handle.key)
          end
        end
      end

    end
  end
end
