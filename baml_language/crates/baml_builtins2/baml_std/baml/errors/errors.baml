class InvalidArgument {
    message: string,
}

class ParseError {
    message: string,
}

class Io {
    message: string,
}

class Timeout {
    message: string,
    duration: root.time.Duration?,
    timeout_type: string,
}

class Unsupported {
    message: string,
}

class AccessError {
    message: string,
}

class RenderPrompt {
    message: string,
}

class LlmClient {
    message: string,
}

class HostCallable {
    message: string,
    class_name: string,
    language: string,
    traceback: string?,
    _handle: root.host.Value,
}

class GenericSdkError {
    message: string,
}

class CompilationError {
    message: string,
}

class TypeMismatch {
    message: string,
}
