class CompilationError {
    message: string,
    diagnostics: root.Diagnostic[],
}

class NotFound {
    message: string,
}

class TypeMismatch {
    message: string,
}

class InvalidArgument {
    message: string,
}
