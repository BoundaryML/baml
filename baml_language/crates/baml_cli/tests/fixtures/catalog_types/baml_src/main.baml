enum Status {
    Active,
    Inactive,
}

class Customer {
    name: string,
    status: Status,
}

class Box<T> {
    value: T,
}

interface Named {
    name: string,
}

type CustomerOrStatus = Customer | Status;

type Tree = int | Tree[];

function EnumArg(status: Status) -> Status {
    status
}

function OptionalEnum(status: Status?) -> Status? {
    status
}

function ClassArg(move customer: Customer) -> Customer {
    customer
}

function Nested(move values: map<string, Box<Status>[]>) -> map<string, Box<Status>[]> {
    values
}

function UnionArg(move value: CustomerOrStatus) -> CustomerOrStatus {
    value
}

function RecursiveArg(move value: Tree) -> Tree {
    value
}

function InterfaceArg(move value: Named) -> Named {
    value
}

function GenericBox<T>(move value: Box<T>) -> Box<T> {
    value
}
