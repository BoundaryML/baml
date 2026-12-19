@propertyWrapper
public struct BamlIndirect<Value> {
    private final class Box {
        var value: Value
        init(_ value: Value) {
            self.value = value
        }
    }

    private var box: Box

    public init(wrappedValue: Value) {
        box = Box(wrappedValue)
    }

    public var wrappedValue: Value {
        get { box.value }
        set {
            if isKnownUniquelyReferenced(&box) {
                box.value = newValue
            } else {
                box = Box(newValue)
            }
        }
    }
}

extension BamlIndirect: Equatable where Value: Equatable {
    public static func == (lhs: BamlIndirect, rhs: BamlIndirect) -> Bool {
        lhs.wrappedValue == rhs.wrappedValue
    }
}

extension BamlIndirect: Hashable where Value: Hashable {
    public func hash(into hasher: inout Hasher) {
        hasher.combine(wrappedValue)
    }
}

extension BamlIndirect: @unchecked Sendable where Value: Sendable {}
