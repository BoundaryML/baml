public enum BamlOptional<Wrapped>: Sendable where Wrapped: Sendable {
    case unset
    case null
    case value(Wrapped)
}

extension BamlOptional: Equatable where Wrapped: Equatable {}
extension BamlOptional: Hashable where Wrapped: Hashable {}

extension BamlOptional: ExpressibleByNilLiteral {
    public init(nilLiteral: ()) {
        self = .null
    }
}

extension BamlOptional {
    public func _appendIfSet(
        _ name: String,
        as slot: BamlSlot<Wrapped>,
        to args: inout [BamlArgument]
    ) {
        switch self {
        case .unset: return
        case .null: args.append(.null(name))
        case .value(let wrapped): args.append(BamlArgument(name, wrapped, as: slot))
        }
    }
}
