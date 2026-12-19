# frozen_string_literal: true

module Baml
  module Bridge
    class Error < StandardError; end

    class RuntimeConfigurationError < Error; end
    class RuntimeLoadError < Error; end

    class IncompatibleRuntimeError < Error; end

    class ProgramInitializationError < Error; end

    class ProgramConflictError < Error; end

    class ForkSafetyError < Error; end
  end
end
