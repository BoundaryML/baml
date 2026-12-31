// Removed stream annotations beside the surviving `@stream.done` / `@stream.done`.

// ── Shared Types ────────────────────────────────────────────

class Education {
    school: string
    year: int
}

class Person {
    name: string
    age: int
}

class Inner {
    value: string
}

// ── Removed field annotations ───────────────────────────────

class ExplicitAnnotations {
    @stream.starts_as("Loading...")
    name: string
    @stream.not_null
    gpa: float
    @stream.type(Education[])
    certifications: Education[]
    @stream.type(never)
    internal: string
}

// ── Surviving: @stream.done and @stream.done ───────────────

class WithDone {
    @stream.done
    type: "resume"
    @stream.done
    name: string
    @stream.done
    @stream.not_null
    id: string
}

@stream.done
class AtomicPoint {
    x: float
    y: float
}

@stream.done
class AtomicWithOverride {
    x: float
    @stream.starts_as(null)
    y: float
}

// ── Removed: @stream.not_null ──────────────────────────────

@stream.not_null
class NotNullEducation {
    school: string
    year: int
}

@stream.not_null
enum NotNullStatus {
    Active
    Inactive
}

class ReferencesNotNull {
    name: string
    education: NotNullEducation
    status: NotNullStatus
    educations: NotNullEducation[]
    optional_education: NotNullEducation?
}

// ── Removed annotations beside surviving ones ───────────────

class AnnotatedResume {
    @stream.done
    name: string
    @stream.not_null
    gpa: float
    @stream.starts_as("Loading...")
    title: string
    @stream.type(never)
    internal_id: string
    @stream.done
    @stream.not_null
    token: string
}

// ── Removed: @stream.starts_as with an enum value ───────────

enum Status {
    Loading
    Ready
    Error
}

class StatusResponse {
    @stream.starts_as("Status.Loading")
    status: Status
    message: string
}

// ── Removed: @stream.type ───────────────────────────────────

class TypeCategoryOverrides {
    @stream.type(string)
    items: Person[]
    @stream.type(int)
    maybe: string?
    @stream.type(never)
    internal: string
    @stream.type(never)
    data: map<string, int>
}

// ── Mixed surviving and removed annotations ─────────────────

class WithDesugaring {
    @stream.done
    done_string: string
    @stream.not_null
    not_null_string: string
    @stream.not_null
    not_null_class: Inner
    @stream.done
    @stream.not_null
    done_and_not_null: string
    @stream.type(never)
    type_never: string
    @stream.type(never)
    type_never_literal: "resume"
}
