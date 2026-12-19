//baml:in_class_only
interface Panic {}

class DivisionByZero {
    dividend: int | bigint,
    implements Panic {}
}

class IndexOutOfBounds {
    index: int,
    length: int,
    implements Panic {}
}

class InvalidFieldAccess {
    field_index: int,
    field_count: int,
    implements Panic {}
}

class MapKeyNotFound {
    key: string,
    implements Panic {}
}

class StackOverflow {
    message: string,
    implements Panic {}
}

class AssertionFailed {
    message: string,
    implements Panic {}
}

class Unreachable {
    message: string,
    implements Panic {}
}

class Cancelled {
    message: string,
    implements Panic {}
}

class UserPanic {
    message: string,
    implements Panic {}
}

class Exit {
    code: int,
    implements Panic {}
}

class AllocFailure {
    message: string,
    implements Panic {}
}

class HostUnavailable {
    resource: string,
    message: string,
    implements Panic {}
}

class NegativeBitShift {
    message: string,
    implements Panic {}
}

class SdkPanic {
    message: string,
    implements Panic {}
}

class HostContractViolation {
    message: string,
    class_name: string?,
    language: string?,
    implements Panic {}
}

class Todo {
    message: string,
    implements Panic {}
}
