rust class Implementation {
    function field(self, interface_field: string, class_field: string? = null) -> Implementation
        throws root.errors.CompilationError
    {
        self._field(interface_field, class_field)
    }

    //rust:allow_object_writes
    rust function _field(self, interface_field: string, class_field: string?) -> Implementation
        throws root.errors.CompilationError
}
