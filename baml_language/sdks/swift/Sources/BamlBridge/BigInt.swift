public struct BamlBigInt: Equatable, Hashable, Sendable, CustomStringConvertible {
    public let hexadecimal: String

    public init(hexadecimal: String) throws {
        guard Self.isCanonical(hexadecimal) else {
            throw BamlBigIntError.noncanonicalHexadecimal(hexadecimal)
        }
        self.hexadecimal = hexadecimal
    }

    public init(_ value: Int) {
        if value < 0 {
            hexadecimal = "-" + String(value.magnitude, radix: 16)
        } else {
            hexadecimal = String(value, radix: 16)
        }
    }

    public var description: String { hexadecimal }

    private static func isCanonical(_ value: String) -> Bool {
        guard !value.isEmpty, value.first != "+" else { return false }
        let negative = value.first == "-"
        let digits = negative ? value.dropFirst() : value[...]
        guard !digits.isEmpty else { return false }
        guard digits.allSatisfy({ ("0"..."9").contains(String($0)) || ("a"..."f").contains(String($0)) }) else {
            return false
        }
        if digits.count > 1 && digits.first == "0" { return false }
        return !(negative && digits == "0")
    }
}

public enum BamlBigIntError: Error, Equatable, CustomStringConvertible {
    case noncanonicalHexadecimal(String)

    public var description: String {
        switch self {
        case .noncanonicalHexadecimal(let value):
            return "BAML bigint must use canonical signed lowercase hexadecimal text; got \(value)"
        }
    }
}
