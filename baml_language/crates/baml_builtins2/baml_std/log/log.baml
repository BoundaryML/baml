//baml:internal
//baml:dispatches to_string
//rust:allow_object_writes
//rust:async
rust function _emit(
    level: int,
    data: unknown,
    event_name: string?,
    file: string,
    line: int,
    column: int,
    function_name: string,
    package_name: string,
) -> void throws never

/// Log an info-level event with any BAML value.
///
/// The value is emitted unchanged as the log event's `data`.
/// Pass a map for structured fields, or pass a string, number, bool,
/// list, class instance, enum variant, or null to inspect that value directly.
/// `event_name` labels the event; null or omitted still emits an unnamed log.
inline function info(data: unknown, event_name: string? = null) -> void throws never {
    _emit(
        2,
        data,
        event_name,
        __FILE__,
        __LINE__,
        __COLUMN__,
        __FUNCTION__,
        __PACKAGE_NAME__,
    )
}

/// Log a debug-level event with any BAML value.
///
/// The value is emitted unchanged as the log event's `data`.
/// Pass a map for structured fields, or pass a string, number, bool,
/// list, class instance, enum variant, or null to inspect that value directly.
/// `event_name` labels the event; null or omitted still emits an unnamed log.
inline function debug(data: unknown, event_name: string? = null) -> void throws never {
    _emit(
        3,
        data,
        event_name,
        __FILE__,
        __LINE__,
        __COLUMN__,
        __FUNCTION__,
        __PACKAGE_NAME__,
    )
}

/// Log a warning-level event with any BAML value.
///
/// The value is emitted unchanged as the log event's `data`.
/// Pass a map for structured fields, or pass a string, number, bool,
/// list, class instance, enum variant, or null to inspect that value directly.
/// `event_name` labels the event; null or omitted still emits an unnamed log.
inline function warn(data: unknown, event_name: string? = null) -> void throws never {
    _emit(
        1,
        data,
        event_name,
        __FILE__,
        __LINE__,
        __COLUMN__,
        __FUNCTION__,
        __PACKAGE_NAME__,
    )
}

/// Log an error-level event with any BAML value.
///
/// The value is emitted unchanged as the log event's `data`.
/// Pass a map for structured fields, or pass a string, number, bool,
/// list, class instance, enum variant, or null to inspect that value directly.
/// `event_name` labels the event; null or omitted still emits an unnamed log.
inline function error(data: unknown, event_name: string? = null) -> void throws never {
    _emit(
        0,
        data,
        event_name,
        __FILE__,
        __LINE__,
        __COLUMN__,
        __FUNCTION__,
        __PACKAGE_NAME__,
    )
}
