#nullable enable

namespace Baml;

public readonly struct BamlUnion<T0, T1> : IEquatable<BamlUnion<T0, T1>>
{
    private readonly byte caseIndex;
    private readonly T0 value0;
    private readonly T1 value1;

    private BamlUnion(byte caseIndex, T0 value0, T1 value1)
    {
        this.caseIndex = caseIndex;
        this.value0 = value0;
        this.value1 = value1;
    }

    public bool IsT0 => caseIndex == 1;

    public T0 AsT0 => caseIndex == 1
        ? value0
        : throw InvalidCase(0);

    public bool IsT1 => caseIndex == 2;

    public T1 AsT1 => caseIndex == 2
        ? value1
        : throw InvalidCase(1);

    public static BamlUnion<T0, T1> FromT0(T0 value) =>
        new(1, value, default!);

    public static BamlUnion<T0, T1> FromT1(T1 value) =>
        new(2, default!, value);

    public TResult Match<TResult>(
        Func<T0, TResult> onT0,
        Func<T1, TResult> onT1)
    {
        ArgumentNullException.ThrowIfNull(onT0);
        ArgumentNullException.ThrowIfNull(onT1);
        return caseIndex switch
        {
            1 => onT0(value0),
            2 => onT1(value1),
            _ => throw InvalidCaseForOperation(),
        };
    }

    public void Switch(
        Action<T0> onT0,
        Action<T1> onT1)
    {
        ArgumentNullException.ThrowIfNull(onT0);
        ArgumentNullException.ThrowIfNull(onT1);
        switch (caseIndex)
        {
            case 1:
                onT0(value0);
                return;
            case 2:
                onT1(value1);
                return;
            default:
                throw InvalidCaseForOperation();
        }
    }

    public static implicit operator BamlUnion<T0, T1>(T0 value) =>
        FromT0(value);

    public static implicit operator BamlUnion<T0, T1>(T1 value) =>
        FromT1(value);

    public bool Equals(BamlUnion<T0, T1> other) =>
        caseIndex == other.caseIndex
        && caseIndex switch
        {
            0 => true,
            1 => EqualityComparer<T0>.Default.Equals(value0, other.value0),
            2 => EqualityComparer<T1>.Default.Equals(value1, other.value1),
            _ => false,
        };

    public override bool Equals(object? obj) =>
        obj is BamlUnion<T0, T1> other && Equals(other);

    public override int GetHashCode() =>
        caseIndex switch
        {
            0 => 0,
            1 => HashCode.Combine(1, EqualityComparer<T0>.Default.GetHashCode(value0!)),
            2 => HashCode.Combine(2, EqualityComparer<T1>.Default.GetHashCode(value1!)),
            _ => 0,
        };

    public static bool operator ==(BamlUnion<T0, T1> left, BamlUnion<T0, T1> right) =>
        left.Equals(right);

    public static bool operator !=(BamlUnion<T0, T1> left, BamlUnion<T0, T1> right) =>
        !left.Equals(right);

    internal int ActiveCaseForCodec => caseIndex switch
    {
        1 => 0,
        2 => 1,
        _ => throw InvalidCaseForOperation(),
    };

    internal object? ValueForCodec => caseIndex switch
    {
        1 => value0,
        2 => value1,
        _ => throw InvalidCaseForOperation(),
    };

    private InvalidOperationException InvalidCase(int requested) =>
        new(
            caseIndex == 0
                ? "The BAML union is uninitialized."
                : $"The BAML union does not contain T{requested}.");

    private InvalidOperationException InvalidCaseForOperation() =>
        new("The BAML union is uninitialized.");
}
public readonly struct BamlUnion<T0, T1, T2> : IEquatable<BamlUnion<T0, T1, T2>>
{
    private readonly byte caseIndex;
    private readonly T0 value0;
    private readonly T1 value1;
    private readonly T2 value2;

    private BamlUnion(byte caseIndex, T0 value0, T1 value1, T2 value2)
    {
        this.caseIndex = caseIndex;
        this.value0 = value0;
        this.value1 = value1;
        this.value2 = value2;
    }

    public bool IsT0 => caseIndex == 1;

    public T0 AsT0 => caseIndex == 1
        ? value0
        : throw InvalidCase(0);

    public bool IsT1 => caseIndex == 2;

    public T1 AsT1 => caseIndex == 2
        ? value1
        : throw InvalidCase(1);

    public bool IsT2 => caseIndex == 3;

    public T2 AsT2 => caseIndex == 3
        ? value2
        : throw InvalidCase(2);

    public static BamlUnion<T0, T1, T2> FromT0(T0 value) =>
        new(1, value, default!, default!);

    public static BamlUnion<T0, T1, T2> FromT1(T1 value) =>
        new(2, default!, value, default!);

    public static BamlUnion<T0, T1, T2> FromT2(T2 value) =>
        new(3, default!, default!, value);

    public TResult Match<TResult>(
        Func<T0, TResult> onT0,
        Func<T1, TResult> onT1,
        Func<T2, TResult> onT2)
    {
        ArgumentNullException.ThrowIfNull(onT0);
        ArgumentNullException.ThrowIfNull(onT1);
        ArgumentNullException.ThrowIfNull(onT2);
        return caseIndex switch
        {
            1 => onT0(value0),
            2 => onT1(value1),
            3 => onT2(value2),
            _ => throw InvalidCaseForOperation(),
        };
    }

    public void Switch(
        Action<T0> onT0,
        Action<T1> onT1,
        Action<T2> onT2)
    {
        ArgumentNullException.ThrowIfNull(onT0);
        ArgumentNullException.ThrowIfNull(onT1);
        ArgumentNullException.ThrowIfNull(onT2);
        switch (caseIndex)
        {
            case 1:
                onT0(value0);
                return;
            case 2:
                onT1(value1);
                return;
            case 3:
                onT2(value2);
                return;
            default:
                throw InvalidCaseForOperation();
        }
    }

    public static implicit operator BamlUnion<T0, T1, T2>(T0 value) =>
        FromT0(value);

    public static implicit operator BamlUnion<T0, T1, T2>(T1 value) =>
        FromT1(value);

    public static implicit operator BamlUnion<T0, T1, T2>(T2 value) =>
        FromT2(value);

    public bool Equals(BamlUnion<T0, T1, T2> other) =>
        caseIndex == other.caseIndex
        && caseIndex switch
        {
            0 => true,
            1 => EqualityComparer<T0>.Default.Equals(value0, other.value0),
            2 => EqualityComparer<T1>.Default.Equals(value1, other.value1),
            3 => EqualityComparer<T2>.Default.Equals(value2, other.value2),
            _ => false,
        };

    public override bool Equals(object? obj) =>
        obj is BamlUnion<T0, T1, T2> other && Equals(other);

    public override int GetHashCode() =>
        caseIndex switch
        {
            0 => 0,
            1 => HashCode.Combine(1, EqualityComparer<T0>.Default.GetHashCode(value0!)),
            2 => HashCode.Combine(2, EqualityComparer<T1>.Default.GetHashCode(value1!)),
            3 => HashCode.Combine(3, EqualityComparer<T2>.Default.GetHashCode(value2!)),
            _ => 0,
        };

    public static bool operator ==(BamlUnion<T0, T1, T2> left, BamlUnion<T0, T1, T2> right) =>
        left.Equals(right);

    public static bool operator !=(BamlUnion<T0, T1, T2> left, BamlUnion<T0, T1, T2> right) =>
        !left.Equals(right);

    internal int ActiveCaseForCodec => caseIndex switch
    {
        1 => 0,
        2 => 1,
        3 => 2,
        _ => throw InvalidCaseForOperation(),
    };

    internal object? ValueForCodec => caseIndex switch
    {
        1 => value0,
        2 => value1,
        3 => value2,
        _ => throw InvalidCaseForOperation(),
    };

    private InvalidOperationException InvalidCase(int requested) =>
        new(
            caseIndex == 0
                ? "The BAML union is uninitialized."
                : $"The BAML union does not contain T{requested}.");

    private InvalidOperationException InvalidCaseForOperation() =>
        new("The BAML union is uninitialized.");
}
public readonly struct BamlUnion<T0, T1, T2, T3> : IEquatable<BamlUnion<T0, T1, T2, T3>>
{
    private readonly byte caseIndex;
    private readonly T0 value0;
    private readonly T1 value1;
    private readonly T2 value2;
    private readonly T3 value3;

    private BamlUnion(byte caseIndex, T0 value0, T1 value1, T2 value2, T3 value3)
    {
        this.caseIndex = caseIndex;
        this.value0 = value0;
        this.value1 = value1;
        this.value2 = value2;
        this.value3 = value3;
    }

    public bool IsT0 => caseIndex == 1;

    public T0 AsT0 => caseIndex == 1
        ? value0
        : throw InvalidCase(0);

    public bool IsT1 => caseIndex == 2;

    public T1 AsT1 => caseIndex == 2
        ? value1
        : throw InvalidCase(1);

    public bool IsT2 => caseIndex == 3;

    public T2 AsT2 => caseIndex == 3
        ? value2
        : throw InvalidCase(2);

    public bool IsT3 => caseIndex == 4;

    public T3 AsT3 => caseIndex == 4
        ? value3
        : throw InvalidCase(3);

    public static BamlUnion<T0, T1, T2, T3> FromT0(T0 value) =>
        new(1, value, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3> FromT1(T1 value) =>
        new(2, default!, value, default!, default!);

    public static BamlUnion<T0, T1, T2, T3> FromT2(T2 value) =>
        new(3, default!, default!, value, default!);

    public static BamlUnion<T0, T1, T2, T3> FromT3(T3 value) =>
        new(4, default!, default!, default!, value);

    public TResult Match<TResult>(
        Func<T0, TResult> onT0,
        Func<T1, TResult> onT1,
        Func<T2, TResult> onT2,
        Func<T3, TResult> onT3)
    {
        ArgumentNullException.ThrowIfNull(onT0);
        ArgumentNullException.ThrowIfNull(onT1);
        ArgumentNullException.ThrowIfNull(onT2);
        ArgumentNullException.ThrowIfNull(onT3);
        return caseIndex switch
        {
            1 => onT0(value0),
            2 => onT1(value1),
            3 => onT2(value2),
            4 => onT3(value3),
            _ => throw InvalidCaseForOperation(),
        };
    }

    public void Switch(
        Action<T0> onT0,
        Action<T1> onT1,
        Action<T2> onT2,
        Action<T3> onT3)
    {
        ArgumentNullException.ThrowIfNull(onT0);
        ArgumentNullException.ThrowIfNull(onT1);
        ArgumentNullException.ThrowIfNull(onT2);
        ArgumentNullException.ThrowIfNull(onT3);
        switch (caseIndex)
        {
            case 1:
                onT0(value0);
                return;
            case 2:
                onT1(value1);
                return;
            case 3:
                onT2(value2);
                return;
            case 4:
                onT3(value3);
                return;
            default:
                throw InvalidCaseForOperation();
        }
    }

    public static implicit operator BamlUnion<T0, T1, T2, T3>(T0 value) =>
        FromT0(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3>(T1 value) =>
        FromT1(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3>(T2 value) =>
        FromT2(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3>(T3 value) =>
        FromT3(value);

    public bool Equals(BamlUnion<T0, T1, T2, T3> other) =>
        caseIndex == other.caseIndex
        && caseIndex switch
        {
            0 => true,
            1 => EqualityComparer<T0>.Default.Equals(value0, other.value0),
            2 => EqualityComparer<T1>.Default.Equals(value1, other.value1),
            3 => EqualityComparer<T2>.Default.Equals(value2, other.value2),
            4 => EqualityComparer<T3>.Default.Equals(value3, other.value3),
            _ => false,
        };

    public override bool Equals(object? obj) =>
        obj is BamlUnion<T0, T1, T2, T3> other && Equals(other);

    public override int GetHashCode() =>
        caseIndex switch
        {
            0 => 0,
            1 => HashCode.Combine(1, EqualityComparer<T0>.Default.GetHashCode(value0!)),
            2 => HashCode.Combine(2, EqualityComparer<T1>.Default.GetHashCode(value1!)),
            3 => HashCode.Combine(3, EqualityComparer<T2>.Default.GetHashCode(value2!)),
            4 => HashCode.Combine(4, EqualityComparer<T3>.Default.GetHashCode(value3!)),
            _ => 0,
        };

    public static bool operator ==(BamlUnion<T0, T1, T2, T3> left, BamlUnion<T0, T1, T2, T3> right) =>
        left.Equals(right);

    public static bool operator !=(BamlUnion<T0, T1, T2, T3> left, BamlUnion<T0, T1, T2, T3> right) =>
        !left.Equals(right);

    internal int ActiveCaseForCodec => caseIndex switch
    {
        1 => 0,
        2 => 1,
        3 => 2,
        4 => 3,
        _ => throw InvalidCaseForOperation(),
    };

    internal object? ValueForCodec => caseIndex switch
    {
        1 => value0,
        2 => value1,
        3 => value2,
        4 => value3,
        _ => throw InvalidCaseForOperation(),
    };

    private InvalidOperationException InvalidCase(int requested) =>
        new(
            caseIndex == 0
                ? "The BAML union is uninitialized."
                : $"The BAML union does not contain T{requested}.");

    private InvalidOperationException InvalidCaseForOperation() =>
        new("The BAML union is uninitialized.");
}

public readonly struct BamlUnion<T0, T1, T2, T3, T4> : IEquatable<BamlUnion<T0, T1, T2, T3, T4>>
{
    private readonly byte caseIndex;
    private readonly T0 value0;
    private readonly T1 value1;
    private readonly T2 value2;
    private readonly T3 value3;
    private readonly T4 value4;

    private BamlUnion(byte caseIndex, T0 value0, T1 value1, T2 value2, T3 value3, T4 value4)
    {
        this.caseIndex = caseIndex;
        this.value0 = value0;
        this.value1 = value1;
        this.value2 = value2;
        this.value3 = value3;
        this.value4 = value4;
    }

    public bool IsT0 => caseIndex == 1;

    public T0 AsT0 => caseIndex == 1
        ? value0
        : throw InvalidCase(0);

    public bool IsT1 => caseIndex == 2;

    public T1 AsT1 => caseIndex == 2
        ? value1
        : throw InvalidCase(1);

    public bool IsT2 => caseIndex == 3;

    public T2 AsT2 => caseIndex == 3
        ? value2
        : throw InvalidCase(2);

    public bool IsT3 => caseIndex == 4;

    public T3 AsT3 => caseIndex == 4
        ? value3
        : throw InvalidCase(3);

    public bool IsT4 => caseIndex == 5;

    public T4 AsT4 => caseIndex == 5
        ? value4
        : throw InvalidCase(4);

    public static BamlUnion<T0, T1, T2, T3, T4> FromT0(T0 value) =>
        new(1, value, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4> FromT1(T1 value) =>
        new(2, default!, value, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4> FromT2(T2 value) =>
        new(3, default!, default!, value, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4> FromT3(T3 value) =>
        new(4, default!, default!, default!, value, default!);

    public static BamlUnion<T0, T1, T2, T3, T4> FromT4(T4 value) =>
        new(5, default!, default!, default!, default!, value);

    public TResult Match<TResult>(
        Func<T0, TResult> onT0,
        Func<T1, TResult> onT1,
        Func<T2, TResult> onT2,
        Func<T3, TResult> onT3,
        Func<T4, TResult> onT4)
    {
        ArgumentNullException.ThrowIfNull(onT0);
        ArgumentNullException.ThrowIfNull(onT1);
        ArgumentNullException.ThrowIfNull(onT2);
        ArgumentNullException.ThrowIfNull(onT3);
        ArgumentNullException.ThrowIfNull(onT4);
        return caseIndex switch
        {
            1 => onT0(value0),
            2 => onT1(value1),
            3 => onT2(value2),
            4 => onT3(value3),
            5 => onT4(value4),
            _ => throw InvalidCaseForOperation(),
        };
    }

    public void Switch(
        Action<T0> onT0,
        Action<T1> onT1,
        Action<T2> onT2,
        Action<T3> onT3,
        Action<T4> onT4)
    {
        ArgumentNullException.ThrowIfNull(onT0);
        ArgumentNullException.ThrowIfNull(onT1);
        ArgumentNullException.ThrowIfNull(onT2);
        ArgumentNullException.ThrowIfNull(onT3);
        ArgumentNullException.ThrowIfNull(onT4);
        switch (caseIndex)
        {
            case 1:
                onT0(value0);
                return;
            case 2:
                onT1(value1);
                return;
            case 3:
                onT2(value2);
                return;
            case 4:
                onT3(value3);
                return;
            case 5:
                onT4(value4);
                return;
            default:
                throw InvalidCaseForOperation();
        }
    }

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4>(T0 value) =>
        FromT0(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4>(T1 value) =>
        FromT1(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4>(T2 value) =>
        FromT2(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4>(T3 value) =>
        FromT3(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4>(T4 value) =>
        FromT4(value);

    public bool Equals(BamlUnion<T0, T1, T2, T3, T4> other) =>
        caseIndex == other.caseIndex
        && caseIndex switch
        {
            0 => true,
            1 => EqualityComparer<T0>.Default.Equals(value0, other.value0),
            2 => EqualityComparer<T1>.Default.Equals(value1, other.value1),
            3 => EqualityComparer<T2>.Default.Equals(value2, other.value2),
            4 => EqualityComparer<T3>.Default.Equals(value3, other.value3),
            5 => EqualityComparer<T4>.Default.Equals(value4, other.value4),
            _ => false,
        };

    public override bool Equals(object? obj) =>
        obj is BamlUnion<T0, T1, T2, T3, T4> other && Equals(other);

    public override int GetHashCode() =>
        caseIndex switch
        {
            0 => 0,
            1 => HashCode.Combine(1, EqualityComparer<T0>.Default.GetHashCode(value0!)),
            2 => HashCode.Combine(2, EqualityComparer<T1>.Default.GetHashCode(value1!)),
            3 => HashCode.Combine(3, EqualityComparer<T2>.Default.GetHashCode(value2!)),
            4 => HashCode.Combine(4, EqualityComparer<T3>.Default.GetHashCode(value3!)),
            5 => HashCode.Combine(5, EqualityComparer<T4>.Default.GetHashCode(value4!)),
            _ => 0,
        };

    public static bool operator ==(BamlUnion<T0, T1, T2, T3, T4> left, BamlUnion<T0, T1, T2, T3, T4> right) =>
        left.Equals(right);

    public static bool operator !=(BamlUnion<T0, T1, T2, T3, T4> left, BamlUnion<T0, T1, T2, T3, T4> right) =>
        !left.Equals(right);

    internal int ActiveCaseForCodec => caseIndex switch
    {
        1 => 0,
        2 => 1,
        3 => 2,
        4 => 3,
        5 => 4,
        _ => throw InvalidCaseForOperation(),
    };

    internal object? ValueForCodec => caseIndex switch
    {
        1 => value0,
        2 => value1,
        3 => value2,
        4 => value3,
        5 => value4,
        _ => throw InvalidCaseForOperation(),
    };

    private InvalidOperationException InvalidCase(int requested) =>
        new(
            caseIndex == 0
                ? "The BAML union is uninitialized."
                : $"The BAML union does not contain T{requested}.");

    private InvalidOperationException InvalidCaseForOperation() =>
        new("The BAML union is uninitialized.");
}

public readonly struct BamlUnion<T0, T1, T2, T3, T4, T5> : IEquatable<BamlUnion<T0, T1, T2, T3, T4, T5>>
{
    private readonly byte caseIndex;
    private readonly T0 value0;
    private readonly T1 value1;
    private readonly T2 value2;
    private readonly T3 value3;
    private readonly T4 value4;
    private readonly T5 value5;

    private BamlUnion(byte caseIndex, T0 value0, T1 value1, T2 value2, T3 value3, T4 value4, T5 value5)
    {
        this.caseIndex = caseIndex;
        this.value0 = value0;
        this.value1 = value1;
        this.value2 = value2;
        this.value3 = value3;
        this.value4 = value4;
        this.value5 = value5;
    }

    public bool IsT0 => caseIndex == 1;

    public T0 AsT0 => caseIndex == 1
        ? value0
        : throw InvalidCase(0);

    public bool IsT1 => caseIndex == 2;

    public T1 AsT1 => caseIndex == 2
        ? value1
        : throw InvalidCase(1);

    public bool IsT2 => caseIndex == 3;

    public T2 AsT2 => caseIndex == 3
        ? value2
        : throw InvalidCase(2);

    public bool IsT3 => caseIndex == 4;

    public T3 AsT3 => caseIndex == 4
        ? value3
        : throw InvalidCase(3);

    public bool IsT4 => caseIndex == 5;

    public T4 AsT4 => caseIndex == 5
        ? value4
        : throw InvalidCase(4);

    public bool IsT5 => caseIndex == 6;

    public T5 AsT5 => caseIndex == 6
        ? value5
        : throw InvalidCase(5);

    public static BamlUnion<T0, T1, T2, T3, T4, T5> FromT0(T0 value) =>
        new(1, value, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5> FromT1(T1 value) =>
        new(2, default!, value, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5> FromT2(T2 value) =>
        new(3, default!, default!, value, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5> FromT3(T3 value) =>
        new(4, default!, default!, default!, value, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5> FromT4(T4 value) =>
        new(5, default!, default!, default!, default!, value, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5> FromT5(T5 value) =>
        new(6, default!, default!, default!, default!, default!, value);

    public TResult Match<TResult>(
        Func<T0, TResult> onT0,
        Func<T1, TResult> onT1,
        Func<T2, TResult> onT2,
        Func<T3, TResult> onT3,
        Func<T4, TResult> onT4,
        Func<T5, TResult> onT5)
    {
        ArgumentNullException.ThrowIfNull(onT0);
        ArgumentNullException.ThrowIfNull(onT1);
        ArgumentNullException.ThrowIfNull(onT2);
        ArgumentNullException.ThrowIfNull(onT3);
        ArgumentNullException.ThrowIfNull(onT4);
        ArgumentNullException.ThrowIfNull(onT5);
        return caseIndex switch
        {
            1 => onT0(value0),
            2 => onT1(value1),
            3 => onT2(value2),
            4 => onT3(value3),
            5 => onT4(value4),
            6 => onT5(value5),
            _ => throw InvalidCaseForOperation(),
        };
    }

    public void Switch(
        Action<T0> onT0,
        Action<T1> onT1,
        Action<T2> onT2,
        Action<T3> onT3,
        Action<T4> onT4,
        Action<T5> onT5)
    {
        ArgumentNullException.ThrowIfNull(onT0);
        ArgumentNullException.ThrowIfNull(onT1);
        ArgumentNullException.ThrowIfNull(onT2);
        ArgumentNullException.ThrowIfNull(onT3);
        ArgumentNullException.ThrowIfNull(onT4);
        ArgumentNullException.ThrowIfNull(onT5);
        switch (caseIndex)
        {
            case 1:
                onT0(value0);
                return;
            case 2:
                onT1(value1);
                return;
            case 3:
                onT2(value2);
                return;
            case 4:
                onT3(value3);
                return;
            case 5:
                onT4(value4);
                return;
            case 6:
                onT5(value5);
                return;
            default:
                throw InvalidCaseForOperation();
        }
    }

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5>(T0 value) =>
        FromT0(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5>(T1 value) =>
        FromT1(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5>(T2 value) =>
        FromT2(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5>(T3 value) =>
        FromT3(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5>(T4 value) =>
        FromT4(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5>(T5 value) =>
        FromT5(value);

    public bool Equals(BamlUnion<T0, T1, T2, T3, T4, T5> other) =>
        caseIndex == other.caseIndex
        && caseIndex switch
        {
            0 => true,
            1 => EqualityComparer<T0>.Default.Equals(value0, other.value0),
            2 => EqualityComparer<T1>.Default.Equals(value1, other.value1),
            3 => EqualityComparer<T2>.Default.Equals(value2, other.value2),
            4 => EqualityComparer<T3>.Default.Equals(value3, other.value3),
            5 => EqualityComparer<T4>.Default.Equals(value4, other.value4),
            6 => EqualityComparer<T5>.Default.Equals(value5, other.value5),
            _ => false,
        };

    public override bool Equals(object? obj) =>
        obj is BamlUnion<T0, T1, T2, T3, T4, T5> other && Equals(other);

    public override int GetHashCode() =>
        caseIndex switch
        {
            0 => 0,
            1 => HashCode.Combine(1, EqualityComparer<T0>.Default.GetHashCode(value0!)),
            2 => HashCode.Combine(2, EqualityComparer<T1>.Default.GetHashCode(value1!)),
            3 => HashCode.Combine(3, EqualityComparer<T2>.Default.GetHashCode(value2!)),
            4 => HashCode.Combine(4, EqualityComparer<T3>.Default.GetHashCode(value3!)),
            5 => HashCode.Combine(5, EqualityComparer<T4>.Default.GetHashCode(value4!)),
            6 => HashCode.Combine(6, EqualityComparer<T5>.Default.GetHashCode(value5!)),
            _ => 0,
        };

    public static bool operator ==(BamlUnion<T0, T1, T2, T3, T4, T5> left, BamlUnion<T0, T1, T2, T3, T4, T5> right) =>
        left.Equals(right);

    public static bool operator !=(BamlUnion<T0, T1, T2, T3, T4, T5> left, BamlUnion<T0, T1, T2, T3, T4, T5> right) =>
        !left.Equals(right);

    internal int ActiveCaseForCodec => caseIndex switch
    {
        1 => 0,
        2 => 1,
        3 => 2,
        4 => 3,
        5 => 4,
        6 => 5,
        _ => throw InvalidCaseForOperation(),
    };

    internal object? ValueForCodec => caseIndex switch
    {
        1 => value0,
        2 => value1,
        3 => value2,
        4 => value3,
        5 => value4,
        6 => value5,
        _ => throw InvalidCaseForOperation(),
    };

    private InvalidOperationException InvalidCase(int requested) =>
        new(
            caseIndex == 0
                ? "The BAML union is uninitialized."
                : $"The BAML union does not contain T{requested}.");

    private InvalidOperationException InvalidCaseForOperation() =>
        new("The BAML union is uninitialized.");
}

public readonly struct BamlUnion<T0, T1, T2, T3, T4, T5, T6> : IEquatable<BamlUnion<T0, T1, T2, T3, T4, T5, T6>>
{
    private readonly byte caseIndex;
    private readonly T0 value0;
    private readonly T1 value1;
    private readonly T2 value2;
    private readonly T3 value3;
    private readonly T4 value4;
    private readonly T5 value5;
    private readonly T6 value6;

    private BamlUnion(byte caseIndex, T0 value0, T1 value1, T2 value2, T3 value3, T4 value4, T5 value5, T6 value6)
    {
        this.caseIndex = caseIndex;
        this.value0 = value0;
        this.value1 = value1;
        this.value2 = value2;
        this.value3 = value3;
        this.value4 = value4;
        this.value5 = value5;
        this.value6 = value6;
    }

    public bool IsT0 => caseIndex == 1;

    public T0 AsT0 => caseIndex == 1
        ? value0
        : throw InvalidCase(0);

    public bool IsT1 => caseIndex == 2;

    public T1 AsT1 => caseIndex == 2
        ? value1
        : throw InvalidCase(1);

    public bool IsT2 => caseIndex == 3;

    public T2 AsT2 => caseIndex == 3
        ? value2
        : throw InvalidCase(2);

    public bool IsT3 => caseIndex == 4;

    public T3 AsT3 => caseIndex == 4
        ? value3
        : throw InvalidCase(3);

    public bool IsT4 => caseIndex == 5;

    public T4 AsT4 => caseIndex == 5
        ? value4
        : throw InvalidCase(4);

    public bool IsT5 => caseIndex == 6;

    public T5 AsT5 => caseIndex == 6
        ? value5
        : throw InvalidCase(5);

    public bool IsT6 => caseIndex == 7;

    public T6 AsT6 => caseIndex == 7
        ? value6
        : throw InvalidCase(6);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6> FromT0(T0 value) =>
        new(1, value, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6> FromT1(T1 value) =>
        new(2, default!, value, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6> FromT2(T2 value) =>
        new(3, default!, default!, value, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6> FromT3(T3 value) =>
        new(4, default!, default!, default!, value, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6> FromT4(T4 value) =>
        new(5, default!, default!, default!, default!, value, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6> FromT5(T5 value) =>
        new(6, default!, default!, default!, default!, default!, value, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6> FromT6(T6 value) =>
        new(7, default!, default!, default!, default!, default!, default!, value);

    public TResult Match<TResult>(
        Func<T0, TResult> onT0,
        Func<T1, TResult> onT1,
        Func<T2, TResult> onT2,
        Func<T3, TResult> onT3,
        Func<T4, TResult> onT4,
        Func<T5, TResult> onT5,
        Func<T6, TResult> onT6)
    {
        ArgumentNullException.ThrowIfNull(onT0);
        ArgumentNullException.ThrowIfNull(onT1);
        ArgumentNullException.ThrowIfNull(onT2);
        ArgumentNullException.ThrowIfNull(onT3);
        ArgumentNullException.ThrowIfNull(onT4);
        ArgumentNullException.ThrowIfNull(onT5);
        ArgumentNullException.ThrowIfNull(onT6);
        return caseIndex switch
        {
            1 => onT0(value0),
            2 => onT1(value1),
            3 => onT2(value2),
            4 => onT3(value3),
            5 => onT4(value4),
            6 => onT5(value5),
            7 => onT6(value6),
            _ => throw InvalidCaseForOperation(),
        };
    }

    public void Switch(
        Action<T0> onT0,
        Action<T1> onT1,
        Action<T2> onT2,
        Action<T3> onT3,
        Action<T4> onT4,
        Action<T5> onT5,
        Action<T6> onT6)
    {
        ArgumentNullException.ThrowIfNull(onT0);
        ArgumentNullException.ThrowIfNull(onT1);
        ArgumentNullException.ThrowIfNull(onT2);
        ArgumentNullException.ThrowIfNull(onT3);
        ArgumentNullException.ThrowIfNull(onT4);
        ArgumentNullException.ThrowIfNull(onT5);
        ArgumentNullException.ThrowIfNull(onT6);
        switch (caseIndex)
        {
            case 1:
                onT0(value0);
                return;
            case 2:
                onT1(value1);
                return;
            case 3:
                onT2(value2);
                return;
            case 4:
                onT3(value3);
                return;
            case 5:
                onT4(value4);
                return;
            case 6:
                onT5(value5);
                return;
            case 7:
                onT6(value6);
                return;
            default:
                throw InvalidCaseForOperation();
        }
    }

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6>(T0 value) =>
        FromT0(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6>(T1 value) =>
        FromT1(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6>(T2 value) =>
        FromT2(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6>(T3 value) =>
        FromT3(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6>(T4 value) =>
        FromT4(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6>(T5 value) =>
        FromT5(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6>(T6 value) =>
        FromT6(value);

    public bool Equals(BamlUnion<T0, T1, T2, T3, T4, T5, T6> other) =>
        caseIndex == other.caseIndex
        && caseIndex switch
        {
            0 => true,
            1 => EqualityComparer<T0>.Default.Equals(value0, other.value0),
            2 => EqualityComparer<T1>.Default.Equals(value1, other.value1),
            3 => EqualityComparer<T2>.Default.Equals(value2, other.value2),
            4 => EqualityComparer<T3>.Default.Equals(value3, other.value3),
            5 => EqualityComparer<T4>.Default.Equals(value4, other.value4),
            6 => EqualityComparer<T5>.Default.Equals(value5, other.value5),
            7 => EqualityComparer<T6>.Default.Equals(value6, other.value6),
            _ => false,
        };

    public override bool Equals(object? obj) =>
        obj is BamlUnion<T0, T1, T2, T3, T4, T5, T6> other && Equals(other);

    public override int GetHashCode() =>
        caseIndex switch
        {
            0 => 0,
            1 => HashCode.Combine(1, EqualityComparer<T0>.Default.GetHashCode(value0!)),
            2 => HashCode.Combine(2, EqualityComparer<T1>.Default.GetHashCode(value1!)),
            3 => HashCode.Combine(3, EqualityComparer<T2>.Default.GetHashCode(value2!)),
            4 => HashCode.Combine(4, EqualityComparer<T3>.Default.GetHashCode(value3!)),
            5 => HashCode.Combine(5, EqualityComparer<T4>.Default.GetHashCode(value4!)),
            6 => HashCode.Combine(6, EqualityComparer<T5>.Default.GetHashCode(value5!)),
            7 => HashCode.Combine(7, EqualityComparer<T6>.Default.GetHashCode(value6!)),
            _ => 0,
        };

    public static bool operator ==(BamlUnion<T0, T1, T2, T3, T4, T5, T6> left, BamlUnion<T0, T1, T2, T3, T4, T5, T6> right) =>
        left.Equals(right);

    public static bool operator !=(BamlUnion<T0, T1, T2, T3, T4, T5, T6> left, BamlUnion<T0, T1, T2, T3, T4, T5, T6> right) =>
        !left.Equals(right);

    internal int ActiveCaseForCodec => caseIndex switch
    {
        1 => 0,
        2 => 1,
        3 => 2,
        4 => 3,
        5 => 4,
        6 => 5,
        7 => 6,
        _ => throw InvalidCaseForOperation(),
    };

    internal object? ValueForCodec => caseIndex switch
    {
        1 => value0,
        2 => value1,
        3 => value2,
        4 => value3,
        5 => value4,
        6 => value5,
        7 => value6,
        _ => throw InvalidCaseForOperation(),
    };

    private InvalidOperationException InvalidCase(int requested) =>
        new(
            caseIndex == 0
                ? "The BAML union is uninitialized."
                : $"The BAML union does not contain T{requested}.");

    private InvalidOperationException InvalidCaseForOperation() =>
        new("The BAML union is uninitialized.");
}

public readonly struct BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7> : IEquatable<BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7>>
{
    private readonly byte caseIndex;
    private readonly T0 value0;
    private readonly T1 value1;
    private readonly T2 value2;
    private readonly T3 value3;
    private readonly T4 value4;
    private readonly T5 value5;
    private readonly T6 value6;
    private readonly T7 value7;

    private BamlUnion(byte caseIndex, T0 value0, T1 value1, T2 value2, T3 value3, T4 value4, T5 value5, T6 value6, T7 value7)
    {
        this.caseIndex = caseIndex;
        this.value0 = value0;
        this.value1 = value1;
        this.value2 = value2;
        this.value3 = value3;
        this.value4 = value4;
        this.value5 = value5;
        this.value6 = value6;
        this.value7 = value7;
    }

    public bool IsT0 => caseIndex == 1;

    public T0 AsT0 => caseIndex == 1
        ? value0
        : throw InvalidCase(0);

    public bool IsT1 => caseIndex == 2;

    public T1 AsT1 => caseIndex == 2
        ? value1
        : throw InvalidCase(1);

    public bool IsT2 => caseIndex == 3;

    public T2 AsT2 => caseIndex == 3
        ? value2
        : throw InvalidCase(2);

    public bool IsT3 => caseIndex == 4;

    public T3 AsT3 => caseIndex == 4
        ? value3
        : throw InvalidCase(3);

    public bool IsT4 => caseIndex == 5;

    public T4 AsT4 => caseIndex == 5
        ? value4
        : throw InvalidCase(4);

    public bool IsT5 => caseIndex == 6;

    public T5 AsT5 => caseIndex == 6
        ? value5
        : throw InvalidCase(5);

    public bool IsT6 => caseIndex == 7;

    public T6 AsT6 => caseIndex == 7
        ? value6
        : throw InvalidCase(6);

    public bool IsT7 => caseIndex == 8;

    public T7 AsT7 => caseIndex == 8
        ? value7
        : throw InvalidCase(7);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7> FromT0(T0 value) =>
        new(1, value, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7> FromT1(T1 value) =>
        new(2, default!, value, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7> FromT2(T2 value) =>
        new(3, default!, default!, value, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7> FromT3(T3 value) =>
        new(4, default!, default!, default!, value, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7> FromT4(T4 value) =>
        new(5, default!, default!, default!, default!, value, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7> FromT5(T5 value) =>
        new(6, default!, default!, default!, default!, default!, value, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7> FromT6(T6 value) =>
        new(7, default!, default!, default!, default!, default!, default!, value, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7> FromT7(T7 value) =>
        new(8, default!, default!, default!, default!, default!, default!, default!, value);

    public TResult Match<TResult>(
        Func<T0, TResult> onT0,
        Func<T1, TResult> onT1,
        Func<T2, TResult> onT2,
        Func<T3, TResult> onT3,
        Func<T4, TResult> onT4,
        Func<T5, TResult> onT5,
        Func<T6, TResult> onT6,
        Func<T7, TResult> onT7)
    {
        ArgumentNullException.ThrowIfNull(onT0);
        ArgumentNullException.ThrowIfNull(onT1);
        ArgumentNullException.ThrowIfNull(onT2);
        ArgumentNullException.ThrowIfNull(onT3);
        ArgumentNullException.ThrowIfNull(onT4);
        ArgumentNullException.ThrowIfNull(onT5);
        ArgumentNullException.ThrowIfNull(onT6);
        ArgumentNullException.ThrowIfNull(onT7);
        return caseIndex switch
        {
            1 => onT0(value0),
            2 => onT1(value1),
            3 => onT2(value2),
            4 => onT3(value3),
            5 => onT4(value4),
            6 => onT5(value5),
            7 => onT6(value6),
            8 => onT7(value7),
            _ => throw InvalidCaseForOperation(),
        };
    }

    public void Switch(
        Action<T0> onT0,
        Action<T1> onT1,
        Action<T2> onT2,
        Action<T3> onT3,
        Action<T4> onT4,
        Action<T5> onT5,
        Action<T6> onT6,
        Action<T7> onT7)
    {
        ArgumentNullException.ThrowIfNull(onT0);
        ArgumentNullException.ThrowIfNull(onT1);
        ArgumentNullException.ThrowIfNull(onT2);
        ArgumentNullException.ThrowIfNull(onT3);
        ArgumentNullException.ThrowIfNull(onT4);
        ArgumentNullException.ThrowIfNull(onT5);
        ArgumentNullException.ThrowIfNull(onT6);
        ArgumentNullException.ThrowIfNull(onT7);
        switch (caseIndex)
        {
            case 1:
                onT0(value0);
                return;
            case 2:
                onT1(value1);
                return;
            case 3:
                onT2(value2);
                return;
            case 4:
                onT3(value3);
                return;
            case 5:
                onT4(value4);
                return;
            case 6:
                onT5(value5);
                return;
            case 7:
                onT6(value6);
                return;
            case 8:
                onT7(value7);
                return;
            default:
                throw InvalidCaseForOperation();
        }
    }

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7>(T0 value) =>
        FromT0(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7>(T1 value) =>
        FromT1(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7>(T2 value) =>
        FromT2(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7>(T3 value) =>
        FromT3(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7>(T4 value) =>
        FromT4(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7>(T5 value) =>
        FromT5(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7>(T6 value) =>
        FromT6(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7>(T7 value) =>
        FromT7(value);

    public bool Equals(BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7> other) =>
        caseIndex == other.caseIndex
        && caseIndex switch
        {
            0 => true,
            1 => EqualityComparer<T0>.Default.Equals(value0, other.value0),
            2 => EqualityComparer<T1>.Default.Equals(value1, other.value1),
            3 => EqualityComparer<T2>.Default.Equals(value2, other.value2),
            4 => EqualityComparer<T3>.Default.Equals(value3, other.value3),
            5 => EqualityComparer<T4>.Default.Equals(value4, other.value4),
            6 => EqualityComparer<T5>.Default.Equals(value5, other.value5),
            7 => EqualityComparer<T6>.Default.Equals(value6, other.value6),
            8 => EqualityComparer<T7>.Default.Equals(value7, other.value7),
            _ => false,
        };

    public override bool Equals(object? obj) =>
        obj is BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7> other && Equals(other);

    public override int GetHashCode() =>
        caseIndex switch
        {
            0 => 0,
            1 => HashCode.Combine(1, EqualityComparer<T0>.Default.GetHashCode(value0!)),
            2 => HashCode.Combine(2, EqualityComparer<T1>.Default.GetHashCode(value1!)),
            3 => HashCode.Combine(3, EqualityComparer<T2>.Default.GetHashCode(value2!)),
            4 => HashCode.Combine(4, EqualityComparer<T3>.Default.GetHashCode(value3!)),
            5 => HashCode.Combine(5, EqualityComparer<T4>.Default.GetHashCode(value4!)),
            6 => HashCode.Combine(6, EqualityComparer<T5>.Default.GetHashCode(value5!)),
            7 => HashCode.Combine(7, EqualityComparer<T6>.Default.GetHashCode(value6!)),
            8 => HashCode.Combine(8, EqualityComparer<T7>.Default.GetHashCode(value7!)),
            _ => 0,
        };

    public static bool operator ==(BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7> left, BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7> right) =>
        left.Equals(right);

    public static bool operator !=(BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7> left, BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7> right) =>
        !left.Equals(right);

    internal int ActiveCaseForCodec => caseIndex switch
    {
        1 => 0,
        2 => 1,
        3 => 2,
        4 => 3,
        5 => 4,
        6 => 5,
        7 => 6,
        8 => 7,
        _ => throw InvalidCaseForOperation(),
    };

    internal object? ValueForCodec => caseIndex switch
    {
        1 => value0,
        2 => value1,
        3 => value2,
        4 => value3,
        5 => value4,
        6 => value5,
        7 => value6,
        8 => value7,
        _ => throw InvalidCaseForOperation(),
    };

    private InvalidOperationException InvalidCase(int requested) =>
        new(
            caseIndex == 0
                ? "The BAML union is uninitialized."
                : $"The BAML union does not contain T{requested}.");

    private InvalidOperationException InvalidCaseForOperation() =>
        new("The BAML union is uninitialized.");
}

public readonly struct BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8> : IEquatable<BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8>>
{
    private readonly byte caseIndex;
    private readonly T0 value0;
    private readonly T1 value1;
    private readonly T2 value2;
    private readonly T3 value3;
    private readonly T4 value4;
    private readonly T5 value5;
    private readonly T6 value6;
    private readonly T7 value7;
    private readonly T8 value8;

    private BamlUnion(byte caseIndex, T0 value0, T1 value1, T2 value2, T3 value3, T4 value4, T5 value5, T6 value6, T7 value7, T8 value8)
    {
        this.caseIndex = caseIndex;
        this.value0 = value0;
        this.value1 = value1;
        this.value2 = value2;
        this.value3 = value3;
        this.value4 = value4;
        this.value5 = value5;
        this.value6 = value6;
        this.value7 = value7;
        this.value8 = value8;
    }

    public bool IsT0 => caseIndex == 1;

    public T0 AsT0 => caseIndex == 1
        ? value0
        : throw InvalidCase(0);

    public bool IsT1 => caseIndex == 2;

    public T1 AsT1 => caseIndex == 2
        ? value1
        : throw InvalidCase(1);

    public bool IsT2 => caseIndex == 3;

    public T2 AsT2 => caseIndex == 3
        ? value2
        : throw InvalidCase(2);

    public bool IsT3 => caseIndex == 4;

    public T3 AsT3 => caseIndex == 4
        ? value3
        : throw InvalidCase(3);

    public bool IsT4 => caseIndex == 5;

    public T4 AsT4 => caseIndex == 5
        ? value4
        : throw InvalidCase(4);

    public bool IsT5 => caseIndex == 6;

    public T5 AsT5 => caseIndex == 6
        ? value5
        : throw InvalidCase(5);

    public bool IsT6 => caseIndex == 7;

    public T6 AsT6 => caseIndex == 7
        ? value6
        : throw InvalidCase(6);

    public bool IsT7 => caseIndex == 8;

    public T7 AsT7 => caseIndex == 8
        ? value7
        : throw InvalidCase(7);

    public bool IsT8 => caseIndex == 9;

    public T8 AsT8 => caseIndex == 9
        ? value8
        : throw InvalidCase(8);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8> FromT0(T0 value) =>
        new(1, value, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8> FromT1(T1 value) =>
        new(2, default!, value, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8> FromT2(T2 value) =>
        new(3, default!, default!, value, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8> FromT3(T3 value) =>
        new(4, default!, default!, default!, value, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8> FromT4(T4 value) =>
        new(5, default!, default!, default!, default!, value, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8> FromT5(T5 value) =>
        new(6, default!, default!, default!, default!, default!, value, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8> FromT6(T6 value) =>
        new(7, default!, default!, default!, default!, default!, default!, value, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8> FromT7(T7 value) =>
        new(8, default!, default!, default!, default!, default!, default!, default!, value, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8> FromT8(T8 value) =>
        new(9, default!, default!, default!, default!, default!, default!, default!, default!, value);

    public TResult Match<TResult>(
        Func<T0, TResult> onT0,
        Func<T1, TResult> onT1,
        Func<T2, TResult> onT2,
        Func<T3, TResult> onT3,
        Func<T4, TResult> onT4,
        Func<T5, TResult> onT5,
        Func<T6, TResult> onT6,
        Func<T7, TResult> onT7,
        Func<T8, TResult> onT8)
    {
        ArgumentNullException.ThrowIfNull(onT0);
        ArgumentNullException.ThrowIfNull(onT1);
        ArgumentNullException.ThrowIfNull(onT2);
        ArgumentNullException.ThrowIfNull(onT3);
        ArgumentNullException.ThrowIfNull(onT4);
        ArgumentNullException.ThrowIfNull(onT5);
        ArgumentNullException.ThrowIfNull(onT6);
        ArgumentNullException.ThrowIfNull(onT7);
        ArgumentNullException.ThrowIfNull(onT8);
        return caseIndex switch
        {
            1 => onT0(value0),
            2 => onT1(value1),
            3 => onT2(value2),
            4 => onT3(value3),
            5 => onT4(value4),
            6 => onT5(value5),
            7 => onT6(value6),
            8 => onT7(value7),
            9 => onT8(value8),
            _ => throw InvalidCaseForOperation(),
        };
    }

    public void Switch(
        Action<T0> onT0,
        Action<T1> onT1,
        Action<T2> onT2,
        Action<T3> onT3,
        Action<T4> onT4,
        Action<T5> onT5,
        Action<T6> onT6,
        Action<T7> onT7,
        Action<T8> onT8)
    {
        ArgumentNullException.ThrowIfNull(onT0);
        ArgumentNullException.ThrowIfNull(onT1);
        ArgumentNullException.ThrowIfNull(onT2);
        ArgumentNullException.ThrowIfNull(onT3);
        ArgumentNullException.ThrowIfNull(onT4);
        ArgumentNullException.ThrowIfNull(onT5);
        ArgumentNullException.ThrowIfNull(onT6);
        ArgumentNullException.ThrowIfNull(onT7);
        ArgumentNullException.ThrowIfNull(onT8);
        switch (caseIndex)
        {
            case 1:
                onT0(value0);
                return;
            case 2:
                onT1(value1);
                return;
            case 3:
                onT2(value2);
                return;
            case 4:
                onT3(value3);
                return;
            case 5:
                onT4(value4);
                return;
            case 6:
                onT5(value5);
                return;
            case 7:
                onT6(value6);
                return;
            case 8:
                onT7(value7);
                return;
            case 9:
                onT8(value8);
                return;
            default:
                throw InvalidCaseForOperation();
        }
    }

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8>(T0 value) =>
        FromT0(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8>(T1 value) =>
        FromT1(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8>(T2 value) =>
        FromT2(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8>(T3 value) =>
        FromT3(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8>(T4 value) =>
        FromT4(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8>(T5 value) =>
        FromT5(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8>(T6 value) =>
        FromT6(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8>(T7 value) =>
        FromT7(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8>(T8 value) =>
        FromT8(value);

    public bool Equals(BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8> other) =>
        caseIndex == other.caseIndex
        && caseIndex switch
        {
            0 => true,
            1 => EqualityComparer<T0>.Default.Equals(value0, other.value0),
            2 => EqualityComparer<T1>.Default.Equals(value1, other.value1),
            3 => EqualityComparer<T2>.Default.Equals(value2, other.value2),
            4 => EqualityComparer<T3>.Default.Equals(value3, other.value3),
            5 => EqualityComparer<T4>.Default.Equals(value4, other.value4),
            6 => EqualityComparer<T5>.Default.Equals(value5, other.value5),
            7 => EqualityComparer<T6>.Default.Equals(value6, other.value6),
            8 => EqualityComparer<T7>.Default.Equals(value7, other.value7),
            9 => EqualityComparer<T8>.Default.Equals(value8, other.value8),
            _ => false,
        };

    public override bool Equals(object? obj) =>
        obj is BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8> other && Equals(other);

    public override int GetHashCode() =>
        caseIndex switch
        {
            0 => 0,
            1 => HashCode.Combine(1, EqualityComparer<T0>.Default.GetHashCode(value0!)),
            2 => HashCode.Combine(2, EqualityComparer<T1>.Default.GetHashCode(value1!)),
            3 => HashCode.Combine(3, EqualityComparer<T2>.Default.GetHashCode(value2!)),
            4 => HashCode.Combine(4, EqualityComparer<T3>.Default.GetHashCode(value3!)),
            5 => HashCode.Combine(5, EqualityComparer<T4>.Default.GetHashCode(value4!)),
            6 => HashCode.Combine(6, EqualityComparer<T5>.Default.GetHashCode(value5!)),
            7 => HashCode.Combine(7, EqualityComparer<T6>.Default.GetHashCode(value6!)),
            8 => HashCode.Combine(8, EqualityComparer<T7>.Default.GetHashCode(value7!)),
            9 => HashCode.Combine(9, EqualityComparer<T8>.Default.GetHashCode(value8!)),
            _ => 0,
        };

    public static bool operator ==(BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8> left, BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8> right) =>
        left.Equals(right);

    public static bool operator !=(BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8> left, BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8> right) =>
        !left.Equals(right);

    internal int ActiveCaseForCodec => caseIndex switch
    {
        1 => 0,
        2 => 1,
        3 => 2,
        4 => 3,
        5 => 4,
        6 => 5,
        7 => 6,
        8 => 7,
        9 => 8,
        _ => throw InvalidCaseForOperation(),
    };

    internal object? ValueForCodec => caseIndex switch
    {
        1 => value0,
        2 => value1,
        3 => value2,
        4 => value3,
        5 => value4,
        6 => value5,
        7 => value6,
        8 => value7,
        9 => value8,
        _ => throw InvalidCaseForOperation(),
    };

    private InvalidOperationException InvalidCase(int requested) =>
        new(
            caseIndex == 0
                ? "The BAML union is uninitialized."
                : $"The BAML union does not contain T{requested}.");

    private InvalidOperationException InvalidCaseForOperation() =>
        new("The BAML union is uninitialized.");
}

public readonly struct BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9> : IEquatable<BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9>>
{
    private readonly byte caseIndex;
    private readonly T0 value0;
    private readonly T1 value1;
    private readonly T2 value2;
    private readonly T3 value3;
    private readonly T4 value4;
    private readonly T5 value5;
    private readonly T6 value6;
    private readonly T7 value7;
    private readonly T8 value8;
    private readonly T9 value9;

    private BamlUnion(byte caseIndex, T0 value0, T1 value1, T2 value2, T3 value3, T4 value4, T5 value5, T6 value6, T7 value7, T8 value8, T9 value9)
    {
        this.caseIndex = caseIndex;
        this.value0 = value0;
        this.value1 = value1;
        this.value2 = value2;
        this.value3 = value3;
        this.value4 = value4;
        this.value5 = value5;
        this.value6 = value6;
        this.value7 = value7;
        this.value8 = value8;
        this.value9 = value9;
    }

    public bool IsT0 => caseIndex == 1;

    public T0 AsT0 => caseIndex == 1
        ? value0
        : throw InvalidCase(0);

    public bool IsT1 => caseIndex == 2;

    public T1 AsT1 => caseIndex == 2
        ? value1
        : throw InvalidCase(1);

    public bool IsT2 => caseIndex == 3;

    public T2 AsT2 => caseIndex == 3
        ? value2
        : throw InvalidCase(2);

    public bool IsT3 => caseIndex == 4;

    public T3 AsT3 => caseIndex == 4
        ? value3
        : throw InvalidCase(3);

    public bool IsT4 => caseIndex == 5;

    public T4 AsT4 => caseIndex == 5
        ? value4
        : throw InvalidCase(4);

    public bool IsT5 => caseIndex == 6;

    public T5 AsT5 => caseIndex == 6
        ? value5
        : throw InvalidCase(5);

    public bool IsT6 => caseIndex == 7;

    public T6 AsT6 => caseIndex == 7
        ? value6
        : throw InvalidCase(6);

    public bool IsT7 => caseIndex == 8;

    public T7 AsT7 => caseIndex == 8
        ? value7
        : throw InvalidCase(7);

    public bool IsT8 => caseIndex == 9;

    public T8 AsT8 => caseIndex == 9
        ? value8
        : throw InvalidCase(8);

    public bool IsT9 => caseIndex == 10;

    public T9 AsT9 => caseIndex == 10
        ? value9
        : throw InvalidCase(9);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9> FromT0(T0 value) =>
        new(1, value, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9> FromT1(T1 value) =>
        new(2, default!, value, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9> FromT2(T2 value) =>
        new(3, default!, default!, value, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9> FromT3(T3 value) =>
        new(4, default!, default!, default!, value, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9> FromT4(T4 value) =>
        new(5, default!, default!, default!, default!, value, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9> FromT5(T5 value) =>
        new(6, default!, default!, default!, default!, default!, value, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9> FromT6(T6 value) =>
        new(7, default!, default!, default!, default!, default!, default!, value, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9> FromT7(T7 value) =>
        new(8, default!, default!, default!, default!, default!, default!, default!, value, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9> FromT8(T8 value) =>
        new(9, default!, default!, default!, default!, default!, default!, default!, default!, value, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9> FromT9(T9 value) =>
        new(10, default!, default!, default!, default!, default!, default!, default!, default!, default!, value);

    public TResult Match<TResult>(
        Func<T0, TResult> onT0,
        Func<T1, TResult> onT1,
        Func<T2, TResult> onT2,
        Func<T3, TResult> onT3,
        Func<T4, TResult> onT4,
        Func<T5, TResult> onT5,
        Func<T6, TResult> onT6,
        Func<T7, TResult> onT7,
        Func<T8, TResult> onT8,
        Func<T9, TResult> onT9)
    {
        ArgumentNullException.ThrowIfNull(onT0);
        ArgumentNullException.ThrowIfNull(onT1);
        ArgumentNullException.ThrowIfNull(onT2);
        ArgumentNullException.ThrowIfNull(onT3);
        ArgumentNullException.ThrowIfNull(onT4);
        ArgumentNullException.ThrowIfNull(onT5);
        ArgumentNullException.ThrowIfNull(onT6);
        ArgumentNullException.ThrowIfNull(onT7);
        ArgumentNullException.ThrowIfNull(onT8);
        ArgumentNullException.ThrowIfNull(onT9);
        return caseIndex switch
        {
            1 => onT0(value0),
            2 => onT1(value1),
            3 => onT2(value2),
            4 => onT3(value3),
            5 => onT4(value4),
            6 => onT5(value5),
            7 => onT6(value6),
            8 => onT7(value7),
            9 => onT8(value8),
            10 => onT9(value9),
            _ => throw InvalidCaseForOperation(),
        };
    }

    public void Switch(
        Action<T0> onT0,
        Action<T1> onT1,
        Action<T2> onT2,
        Action<T3> onT3,
        Action<T4> onT4,
        Action<T5> onT5,
        Action<T6> onT6,
        Action<T7> onT7,
        Action<T8> onT8,
        Action<T9> onT9)
    {
        ArgumentNullException.ThrowIfNull(onT0);
        ArgumentNullException.ThrowIfNull(onT1);
        ArgumentNullException.ThrowIfNull(onT2);
        ArgumentNullException.ThrowIfNull(onT3);
        ArgumentNullException.ThrowIfNull(onT4);
        ArgumentNullException.ThrowIfNull(onT5);
        ArgumentNullException.ThrowIfNull(onT6);
        ArgumentNullException.ThrowIfNull(onT7);
        ArgumentNullException.ThrowIfNull(onT8);
        ArgumentNullException.ThrowIfNull(onT9);
        switch (caseIndex)
        {
            case 1:
                onT0(value0);
                return;
            case 2:
                onT1(value1);
                return;
            case 3:
                onT2(value2);
                return;
            case 4:
                onT3(value3);
                return;
            case 5:
                onT4(value4);
                return;
            case 6:
                onT5(value5);
                return;
            case 7:
                onT6(value6);
                return;
            case 8:
                onT7(value7);
                return;
            case 9:
                onT8(value8);
                return;
            case 10:
                onT9(value9);
                return;
            default:
                throw InvalidCaseForOperation();
        }
    }

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9>(T0 value) =>
        FromT0(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9>(T1 value) =>
        FromT1(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9>(T2 value) =>
        FromT2(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9>(T3 value) =>
        FromT3(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9>(T4 value) =>
        FromT4(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9>(T5 value) =>
        FromT5(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9>(T6 value) =>
        FromT6(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9>(T7 value) =>
        FromT7(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9>(T8 value) =>
        FromT8(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9>(T9 value) =>
        FromT9(value);

    public bool Equals(BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9> other) =>
        caseIndex == other.caseIndex
        && caseIndex switch
        {
            0 => true,
            1 => EqualityComparer<T0>.Default.Equals(value0, other.value0),
            2 => EqualityComparer<T1>.Default.Equals(value1, other.value1),
            3 => EqualityComparer<T2>.Default.Equals(value2, other.value2),
            4 => EqualityComparer<T3>.Default.Equals(value3, other.value3),
            5 => EqualityComparer<T4>.Default.Equals(value4, other.value4),
            6 => EqualityComparer<T5>.Default.Equals(value5, other.value5),
            7 => EqualityComparer<T6>.Default.Equals(value6, other.value6),
            8 => EqualityComparer<T7>.Default.Equals(value7, other.value7),
            9 => EqualityComparer<T8>.Default.Equals(value8, other.value8),
            10 => EqualityComparer<T9>.Default.Equals(value9, other.value9),
            _ => false,
        };

    public override bool Equals(object? obj) =>
        obj is BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9> other && Equals(other);

    public override int GetHashCode() =>
        caseIndex switch
        {
            0 => 0,
            1 => HashCode.Combine(1, EqualityComparer<T0>.Default.GetHashCode(value0!)),
            2 => HashCode.Combine(2, EqualityComparer<T1>.Default.GetHashCode(value1!)),
            3 => HashCode.Combine(3, EqualityComparer<T2>.Default.GetHashCode(value2!)),
            4 => HashCode.Combine(4, EqualityComparer<T3>.Default.GetHashCode(value3!)),
            5 => HashCode.Combine(5, EqualityComparer<T4>.Default.GetHashCode(value4!)),
            6 => HashCode.Combine(6, EqualityComparer<T5>.Default.GetHashCode(value5!)),
            7 => HashCode.Combine(7, EqualityComparer<T6>.Default.GetHashCode(value6!)),
            8 => HashCode.Combine(8, EqualityComparer<T7>.Default.GetHashCode(value7!)),
            9 => HashCode.Combine(9, EqualityComparer<T8>.Default.GetHashCode(value8!)),
            10 => HashCode.Combine(10, EqualityComparer<T9>.Default.GetHashCode(value9!)),
            _ => 0,
        };

    public static bool operator ==(BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9> left, BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9> right) =>
        left.Equals(right);

    public static bool operator !=(BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9> left, BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9> right) =>
        !left.Equals(right);

    internal int ActiveCaseForCodec => caseIndex switch
    {
        1 => 0,
        2 => 1,
        3 => 2,
        4 => 3,
        5 => 4,
        6 => 5,
        7 => 6,
        8 => 7,
        9 => 8,
        10 => 9,
        _ => throw InvalidCaseForOperation(),
    };

    internal object? ValueForCodec => caseIndex switch
    {
        1 => value0,
        2 => value1,
        3 => value2,
        4 => value3,
        5 => value4,
        6 => value5,
        7 => value6,
        8 => value7,
        9 => value8,
        10 => value9,
        _ => throw InvalidCaseForOperation(),
    };

    private InvalidOperationException InvalidCase(int requested) =>
        new(
            caseIndex == 0
                ? "The BAML union is uninitialized."
                : $"The BAML union does not contain T{requested}.");

    private InvalidOperationException InvalidCaseForOperation() =>
        new("The BAML union is uninitialized.");
}

public readonly struct BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10> : IEquatable<BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10>>
{
    private readonly byte caseIndex;
    private readonly T0 value0;
    private readonly T1 value1;
    private readonly T2 value2;
    private readonly T3 value3;
    private readonly T4 value4;
    private readonly T5 value5;
    private readonly T6 value6;
    private readonly T7 value7;
    private readonly T8 value8;
    private readonly T9 value9;
    private readonly T10 value10;

    private BamlUnion(byte caseIndex, T0 value0, T1 value1, T2 value2, T3 value3, T4 value4, T5 value5, T6 value6, T7 value7, T8 value8, T9 value9, T10 value10)
    {
        this.caseIndex = caseIndex;
        this.value0 = value0;
        this.value1 = value1;
        this.value2 = value2;
        this.value3 = value3;
        this.value4 = value4;
        this.value5 = value5;
        this.value6 = value6;
        this.value7 = value7;
        this.value8 = value8;
        this.value9 = value9;
        this.value10 = value10;
    }

    public bool IsT0 => caseIndex == 1;

    public T0 AsT0 => caseIndex == 1
        ? value0
        : throw InvalidCase(0);

    public bool IsT1 => caseIndex == 2;

    public T1 AsT1 => caseIndex == 2
        ? value1
        : throw InvalidCase(1);

    public bool IsT2 => caseIndex == 3;

    public T2 AsT2 => caseIndex == 3
        ? value2
        : throw InvalidCase(2);

    public bool IsT3 => caseIndex == 4;

    public T3 AsT3 => caseIndex == 4
        ? value3
        : throw InvalidCase(3);

    public bool IsT4 => caseIndex == 5;

    public T4 AsT4 => caseIndex == 5
        ? value4
        : throw InvalidCase(4);

    public bool IsT5 => caseIndex == 6;

    public T5 AsT5 => caseIndex == 6
        ? value5
        : throw InvalidCase(5);

    public bool IsT6 => caseIndex == 7;

    public T6 AsT6 => caseIndex == 7
        ? value6
        : throw InvalidCase(6);

    public bool IsT7 => caseIndex == 8;

    public T7 AsT7 => caseIndex == 8
        ? value7
        : throw InvalidCase(7);

    public bool IsT8 => caseIndex == 9;

    public T8 AsT8 => caseIndex == 9
        ? value8
        : throw InvalidCase(8);

    public bool IsT9 => caseIndex == 10;

    public T9 AsT9 => caseIndex == 10
        ? value9
        : throw InvalidCase(9);

    public bool IsT10 => caseIndex == 11;

    public T10 AsT10 => caseIndex == 11
        ? value10
        : throw InvalidCase(10);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10> FromT0(T0 value) =>
        new(1, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10> FromT1(T1 value) =>
        new(2, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10> FromT2(T2 value) =>
        new(3, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10> FromT3(T3 value) =>
        new(4, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10> FromT4(T4 value) =>
        new(5, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10> FromT5(T5 value) =>
        new(6, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10> FromT6(T6 value) =>
        new(7, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10> FromT7(T7 value) =>
        new(8, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10> FromT8(T8 value) =>
        new(9, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10> FromT9(T9 value) =>
        new(10, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10> FromT10(T10 value) =>
        new(11, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value);

    public TResult Match<TResult>(
        Func<T0, TResult> onT0,
        Func<T1, TResult> onT1,
        Func<T2, TResult> onT2,
        Func<T3, TResult> onT3,
        Func<T4, TResult> onT4,
        Func<T5, TResult> onT5,
        Func<T6, TResult> onT6,
        Func<T7, TResult> onT7,
        Func<T8, TResult> onT8,
        Func<T9, TResult> onT9,
        Func<T10, TResult> onT10)
    {
        ArgumentNullException.ThrowIfNull(onT0);
        ArgumentNullException.ThrowIfNull(onT1);
        ArgumentNullException.ThrowIfNull(onT2);
        ArgumentNullException.ThrowIfNull(onT3);
        ArgumentNullException.ThrowIfNull(onT4);
        ArgumentNullException.ThrowIfNull(onT5);
        ArgumentNullException.ThrowIfNull(onT6);
        ArgumentNullException.ThrowIfNull(onT7);
        ArgumentNullException.ThrowIfNull(onT8);
        ArgumentNullException.ThrowIfNull(onT9);
        ArgumentNullException.ThrowIfNull(onT10);
        return caseIndex switch
        {
            1 => onT0(value0),
            2 => onT1(value1),
            3 => onT2(value2),
            4 => onT3(value3),
            5 => onT4(value4),
            6 => onT5(value5),
            7 => onT6(value6),
            8 => onT7(value7),
            9 => onT8(value8),
            10 => onT9(value9),
            11 => onT10(value10),
            _ => throw InvalidCaseForOperation(),
        };
    }

    public void Switch(
        Action<T0> onT0,
        Action<T1> onT1,
        Action<T2> onT2,
        Action<T3> onT3,
        Action<T4> onT4,
        Action<T5> onT5,
        Action<T6> onT6,
        Action<T7> onT7,
        Action<T8> onT8,
        Action<T9> onT9,
        Action<T10> onT10)
    {
        ArgumentNullException.ThrowIfNull(onT0);
        ArgumentNullException.ThrowIfNull(onT1);
        ArgumentNullException.ThrowIfNull(onT2);
        ArgumentNullException.ThrowIfNull(onT3);
        ArgumentNullException.ThrowIfNull(onT4);
        ArgumentNullException.ThrowIfNull(onT5);
        ArgumentNullException.ThrowIfNull(onT6);
        ArgumentNullException.ThrowIfNull(onT7);
        ArgumentNullException.ThrowIfNull(onT8);
        ArgumentNullException.ThrowIfNull(onT9);
        ArgumentNullException.ThrowIfNull(onT10);
        switch (caseIndex)
        {
            case 1:
                onT0(value0);
                return;
            case 2:
                onT1(value1);
                return;
            case 3:
                onT2(value2);
                return;
            case 4:
                onT3(value3);
                return;
            case 5:
                onT4(value4);
                return;
            case 6:
                onT5(value5);
                return;
            case 7:
                onT6(value6);
                return;
            case 8:
                onT7(value7);
                return;
            case 9:
                onT8(value8);
                return;
            case 10:
                onT9(value9);
                return;
            case 11:
                onT10(value10);
                return;
            default:
                throw InvalidCaseForOperation();
        }
    }

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10>(T0 value) =>
        FromT0(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10>(T1 value) =>
        FromT1(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10>(T2 value) =>
        FromT2(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10>(T3 value) =>
        FromT3(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10>(T4 value) =>
        FromT4(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10>(T5 value) =>
        FromT5(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10>(T6 value) =>
        FromT6(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10>(T7 value) =>
        FromT7(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10>(T8 value) =>
        FromT8(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10>(T9 value) =>
        FromT9(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10>(T10 value) =>
        FromT10(value);

    public bool Equals(BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10> other) =>
        caseIndex == other.caseIndex
        && caseIndex switch
        {
            0 => true,
            1 => EqualityComparer<T0>.Default.Equals(value0, other.value0),
            2 => EqualityComparer<T1>.Default.Equals(value1, other.value1),
            3 => EqualityComparer<T2>.Default.Equals(value2, other.value2),
            4 => EqualityComparer<T3>.Default.Equals(value3, other.value3),
            5 => EqualityComparer<T4>.Default.Equals(value4, other.value4),
            6 => EqualityComparer<T5>.Default.Equals(value5, other.value5),
            7 => EqualityComparer<T6>.Default.Equals(value6, other.value6),
            8 => EqualityComparer<T7>.Default.Equals(value7, other.value7),
            9 => EqualityComparer<T8>.Default.Equals(value8, other.value8),
            10 => EqualityComparer<T9>.Default.Equals(value9, other.value9),
            11 => EqualityComparer<T10>.Default.Equals(value10, other.value10),
            _ => false,
        };

    public override bool Equals(object? obj) =>
        obj is BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10> other && Equals(other);

    public override int GetHashCode() =>
        caseIndex switch
        {
            0 => 0,
            1 => HashCode.Combine(1, EqualityComparer<T0>.Default.GetHashCode(value0!)),
            2 => HashCode.Combine(2, EqualityComparer<T1>.Default.GetHashCode(value1!)),
            3 => HashCode.Combine(3, EqualityComparer<T2>.Default.GetHashCode(value2!)),
            4 => HashCode.Combine(4, EqualityComparer<T3>.Default.GetHashCode(value3!)),
            5 => HashCode.Combine(5, EqualityComparer<T4>.Default.GetHashCode(value4!)),
            6 => HashCode.Combine(6, EqualityComparer<T5>.Default.GetHashCode(value5!)),
            7 => HashCode.Combine(7, EqualityComparer<T6>.Default.GetHashCode(value6!)),
            8 => HashCode.Combine(8, EqualityComparer<T7>.Default.GetHashCode(value7!)),
            9 => HashCode.Combine(9, EqualityComparer<T8>.Default.GetHashCode(value8!)),
            10 => HashCode.Combine(10, EqualityComparer<T9>.Default.GetHashCode(value9!)),
            11 => HashCode.Combine(11, EqualityComparer<T10>.Default.GetHashCode(value10!)),
            _ => 0,
        };

    public static bool operator ==(BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10> left, BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10> right) =>
        left.Equals(right);

    public static bool operator !=(BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10> left, BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10> right) =>
        !left.Equals(right);

    internal int ActiveCaseForCodec => caseIndex switch
    {
        1 => 0,
        2 => 1,
        3 => 2,
        4 => 3,
        5 => 4,
        6 => 5,
        7 => 6,
        8 => 7,
        9 => 8,
        10 => 9,
        11 => 10,
        _ => throw InvalidCaseForOperation(),
    };

    internal object? ValueForCodec => caseIndex switch
    {
        1 => value0,
        2 => value1,
        3 => value2,
        4 => value3,
        5 => value4,
        6 => value5,
        7 => value6,
        8 => value7,
        9 => value8,
        10 => value9,
        11 => value10,
        _ => throw InvalidCaseForOperation(),
    };

    private InvalidOperationException InvalidCase(int requested) =>
        new(
            caseIndex == 0
                ? "The BAML union is uninitialized."
                : $"The BAML union does not contain T{requested}.");

    private InvalidOperationException InvalidCaseForOperation() =>
        new("The BAML union is uninitialized.");
}

public readonly struct BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11> : IEquatable<BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11>>
{
    private readonly byte caseIndex;
    private readonly T0 value0;
    private readonly T1 value1;
    private readonly T2 value2;
    private readonly T3 value3;
    private readonly T4 value4;
    private readonly T5 value5;
    private readonly T6 value6;
    private readonly T7 value7;
    private readonly T8 value8;
    private readonly T9 value9;
    private readonly T10 value10;
    private readonly T11 value11;

    private BamlUnion(byte caseIndex, T0 value0, T1 value1, T2 value2, T3 value3, T4 value4, T5 value5, T6 value6, T7 value7, T8 value8, T9 value9, T10 value10, T11 value11)
    {
        this.caseIndex = caseIndex;
        this.value0 = value0;
        this.value1 = value1;
        this.value2 = value2;
        this.value3 = value3;
        this.value4 = value4;
        this.value5 = value5;
        this.value6 = value6;
        this.value7 = value7;
        this.value8 = value8;
        this.value9 = value9;
        this.value10 = value10;
        this.value11 = value11;
    }

    public bool IsT0 => caseIndex == 1;

    public T0 AsT0 => caseIndex == 1
        ? value0
        : throw InvalidCase(0);

    public bool IsT1 => caseIndex == 2;

    public T1 AsT1 => caseIndex == 2
        ? value1
        : throw InvalidCase(1);

    public bool IsT2 => caseIndex == 3;

    public T2 AsT2 => caseIndex == 3
        ? value2
        : throw InvalidCase(2);

    public bool IsT3 => caseIndex == 4;

    public T3 AsT3 => caseIndex == 4
        ? value3
        : throw InvalidCase(3);

    public bool IsT4 => caseIndex == 5;

    public T4 AsT4 => caseIndex == 5
        ? value4
        : throw InvalidCase(4);

    public bool IsT5 => caseIndex == 6;

    public T5 AsT5 => caseIndex == 6
        ? value5
        : throw InvalidCase(5);

    public bool IsT6 => caseIndex == 7;

    public T6 AsT6 => caseIndex == 7
        ? value6
        : throw InvalidCase(6);

    public bool IsT7 => caseIndex == 8;

    public T7 AsT7 => caseIndex == 8
        ? value7
        : throw InvalidCase(7);

    public bool IsT8 => caseIndex == 9;

    public T8 AsT8 => caseIndex == 9
        ? value8
        : throw InvalidCase(8);

    public bool IsT9 => caseIndex == 10;

    public T9 AsT9 => caseIndex == 10
        ? value9
        : throw InvalidCase(9);

    public bool IsT10 => caseIndex == 11;

    public T10 AsT10 => caseIndex == 11
        ? value10
        : throw InvalidCase(10);

    public bool IsT11 => caseIndex == 12;

    public T11 AsT11 => caseIndex == 12
        ? value11
        : throw InvalidCase(11);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11> FromT0(T0 value) =>
        new(1, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11> FromT1(T1 value) =>
        new(2, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11> FromT2(T2 value) =>
        new(3, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11> FromT3(T3 value) =>
        new(4, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11> FromT4(T4 value) =>
        new(5, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11> FromT5(T5 value) =>
        new(6, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11> FromT6(T6 value) =>
        new(7, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11> FromT7(T7 value) =>
        new(8, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11> FromT8(T8 value) =>
        new(9, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11> FromT9(T9 value) =>
        new(10, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11> FromT10(T10 value) =>
        new(11, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11> FromT11(T11 value) =>
        new(12, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value);

    public TResult Match<TResult>(
        Func<T0, TResult> onT0,
        Func<T1, TResult> onT1,
        Func<T2, TResult> onT2,
        Func<T3, TResult> onT3,
        Func<T4, TResult> onT4,
        Func<T5, TResult> onT5,
        Func<T6, TResult> onT6,
        Func<T7, TResult> onT7,
        Func<T8, TResult> onT8,
        Func<T9, TResult> onT9,
        Func<T10, TResult> onT10,
        Func<T11, TResult> onT11)
    {
        ArgumentNullException.ThrowIfNull(onT0);
        ArgumentNullException.ThrowIfNull(onT1);
        ArgumentNullException.ThrowIfNull(onT2);
        ArgumentNullException.ThrowIfNull(onT3);
        ArgumentNullException.ThrowIfNull(onT4);
        ArgumentNullException.ThrowIfNull(onT5);
        ArgumentNullException.ThrowIfNull(onT6);
        ArgumentNullException.ThrowIfNull(onT7);
        ArgumentNullException.ThrowIfNull(onT8);
        ArgumentNullException.ThrowIfNull(onT9);
        ArgumentNullException.ThrowIfNull(onT10);
        ArgumentNullException.ThrowIfNull(onT11);
        return caseIndex switch
        {
            1 => onT0(value0),
            2 => onT1(value1),
            3 => onT2(value2),
            4 => onT3(value3),
            5 => onT4(value4),
            6 => onT5(value5),
            7 => onT6(value6),
            8 => onT7(value7),
            9 => onT8(value8),
            10 => onT9(value9),
            11 => onT10(value10),
            12 => onT11(value11),
            _ => throw InvalidCaseForOperation(),
        };
    }

    public void Switch(
        Action<T0> onT0,
        Action<T1> onT1,
        Action<T2> onT2,
        Action<T3> onT3,
        Action<T4> onT4,
        Action<T5> onT5,
        Action<T6> onT6,
        Action<T7> onT7,
        Action<T8> onT8,
        Action<T9> onT9,
        Action<T10> onT10,
        Action<T11> onT11)
    {
        ArgumentNullException.ThrowIfNull(onT0);
        ArgumentNullException.ThrowIfNull(onT1);
        ArgumentNullException.ThrowIfNull(onT2);
        ArgumentNullException.ThrowIfNull(onT3);
        ArgumentNullException.ThrowIfNull(onT4);
        ArgumentNullException.ThrowIfNull(onT5);
        ArgumentNullException.ThrowIfNull(onT6);
        ArgumentNullException.ThrowIfNull(onT7);
        ArgumentNullException.ThrowIfNull(onT8);
        ArgumentNullException.ThrowIfNull(onT9);
        ArgumentNullException.ThrowIfNull(onT10);
        ArgumentNullException.ThrowIfNull(onT11);
        switch (caseIndex)
        {
            case 1:
                onT0(value0);
                return;
            case 2:
                onT1(value1);
                return;
            case 3:
                onT2(value2);
                return;
            case 4:
                onT3(value3);
                return;
            case 5:
                onT4(value4);
                return;
            case 6:
                onT5(value5);
                return;
            case 7:
                onT6(value6);
                return;
            case 8:
                onT7(value7);
                return;
            case 9:
                onT8(value8);
                return;
            case 10:
                onT9(value9);
                return;
            case 11:
                onT10(value10);
                return;
            case 12:
                onT11(value11);
                return;
            default:
                throw InvalidCaseForOperation();
        }
    }

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11>(T0 value) =>
        FromT0(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11>(T1 value) =>
        FromT1(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11>(T2 value) =>
        FromT2(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11>(T3 value) =>
        FromT3(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11>(T4 value) =>
        FromT4(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11>(T5 value) =>
        FromT5(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11>(T6 value) =>
        FromT6(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11>(T7 value) =>
        FromT7(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11>(T8 value) =>
        FromT8(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11>(T9 value) =>
        FromT9(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11>(T10 value) =>
        FromT10(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11>(T11 value) =>
        FromT11(value);

    public bool Equals(BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11> other) =>
        caseIndex == other.caseIndex
        && caseIndex switch
        {
            0 => true,
            1 => EqualityComparer<T0>.Default.Equals(value0, other.value0),
            2 => EqualityComparer<T1>.Default.Equals(value1, other.value1),
            3 => EqualityComparer<T2>.Default.Equals(value2, other.value2),
            4 => EqualityComparer<T3>.Default.Equals(value3, other.value3),
            5 => EqualityComparer<T4>.Default.Equals(value4, other.value4),
            6 => EqualityComparer<T5>.Default.Equals(value5, other.value5),
            7 => EqualityComparer<T6>.Default.Equals(value6, other.value6),
            8 => EqualityComparer<T7>.Default.Equals(value7, other.value7),
            9 => EqualityComparer<T8>.Default.Equals(value8, other.value8),
            10 => EqualityComparer<T9>.Default.Equals(value9, other.value9),
            11 => EqualityComparer<T10>.Default.Equals(value10, other.value10),
            12 => EqualityComparer<T11>.Default.Equals(value11, other.value11),
            _ => false,
        };

    public override bool Equals(object? obj) =>
        obj is BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11> other && Equals(other);

    public override int GetHashCode() =>
        caseIndex switch
        {
            0 => 0,
            1 => HashCode.Combine(1, EqualityComparer<T0>.Default.GetHashCode(value0!)),
            2 => HashCode.Combine(2, EqualityComparer<T1>.Default.GetHashCode(value1!)),
            3 => HashCode.Combine(3, EqualityComparer<T2>.Default.GetHashCode(value2!)),
            4 => HashCode.Combine(4, EqualityComparer<T3>.Default.GetHashCode(value3!)),
            5 => HashCode.Combine(5, EqualityComparer<T4>.Default.GetHashCode(value4!)),
            6 => HashCode.Combine(6, EqualityComparer<T5>.Default.GetHashCode(value5!)),
            7 => HashCode.Combine(7, EqualityComparer<T6>.Default.GetHashCode(value6!)),
            8 => HashCode.Combine(8, EqualityComparer<T7>.Default.GetHashCode(value7!)),
            9 => HashCode.Combine(9, EqualityComparer<T8>.Default.GetHashCode(value8!)),
            10 => HashCode.Combine(10, EqualityComparer<T9>.Default.GetHashCode(value9!)),
            11 => HashCode.Combine(11, EqualityComparer<T10>.Default.GetHashCode(value10!)),
            12 => HashCode.Combine(12, EqualityComparer<T11>.Default.GetHashCode(value11!)),
            _ => 0,
        };

    public static bool operator ==(BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11> left, BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11> right) =>
        left.Equals(right);

    public static bool operator !=(BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11> left, BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11> right) =>
        !left.Equals(right);

    internal int ActiveCaseForCodec => caseIndex switch
    {
        1 => 0,
        2 => 1,
        3 => 2,
        4 => 3,
        5 => 4,
        6 => 5,
        7 => 6,
        8 => 7,
        9 => 8,
        10 => 9,
        11 => 10,
        12 => 11,
        _ => throw InvalidCaseForOperation(),
    };

    internal object? ValueForCodec => caseIndex switch
    {
        1 => value0,
        2 => value1,
        3 => value2,
        4 => value3,
        5 => value4,
        6 => value5,
        7 => value6,
        8 => value7,
        9 => value8,
        10 => value9,
        11 => value10,
        12 => value11,
        _ => throw InvalidCaseForOperation(),
    };

    private InvalidOperationException InvalidCase(int requested) =>
        new(
            caseIndex == 0
                ? "The BAML union is uninitialized."
                : $"The BAML union does not contain T{requested}.");

    private InvalidOperationException InvalidCaseForOperation() =>
        new("The BAML union is uninitialized.");
}

public readonly struct BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12> : IEquatable<BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12>>
{
    private readonly byte caseIndex;
    private readonly T0 value0;
    private readonly T1 value1;
    private readonly T2 value2;
    private readonly T3 value3;
    private readonly T4 value4;
    private readonly T5 value5;
    private readonly T6 value6;
    private readonly T7 value7;
    private readonly T8 value8;
    private readonly T9 value9;
    private readonly T10 value10;
    private readonly T11 value11;
    private readonly T12 value12;

    private BamlUnion(byte caseIndex, T0 value0, T1 value1, T2 value2, T3 value3, T4 value4, T5 value5, T6 value6, T7 value7, T8 value8, T9 value9, T10 value10, T11 value11, T12 value12)
    {
        this.caseIndex = caseIndex;
        this.value0 = value0;
        this.value1 = value1;
        this.value2 = value2;
        this.value3 = value3;
        this.value4 = value4;
        this.value5 = value5;
        this.value6 = value6;
        this.value7 = value7;
        this.value8 = value8;
        this.value9 = value9;
        this.value10 = value10;
        this.value11 = value11;
        this.value12 = value12;
    }

    public bool IsT0 => caseIndex == 1;

    public T0 AsT0 => caseIndex == 1
        ? value0
        : throw InvalidCase(0);

    public bool IsT1 => caseIndex == 2;

    public T1 AsT1 => caseIndex == 2
        ? value1
        : throw InvalidCase(1);

    public bool IsT2 => caseIndex == 3;

    public T2 AsT2 => caseIndex == 3
        ? value2
        : throw InvalidCase(2);

    public bool IsT3 => caseIndex == 4;

    public T3 AsT3 => caseIndex == 4
        ? value3
        : throw InvalidCase(3);

    public bool IsT4 => caseIndex == 5;

    public T4 AsT4 => caseIndex == 5
        ? value4
        : throw InvalidCase(4);

    public bool IsT5 => caseIndex == 6;

    public T5 AsT5 => caseIndex == 6
        ? value5
        : throw InvalidCase(5);

    public bool IsT6 => caseIndex == 7;

    public T6 AsT6 => caseIndex == 7
        ? value6
        : throw InvalidCase(6);

    public bool IsT7 => caseIndex == 8;

    public T7 AsT7 => caseIndex == 8
        ? value7
        : throw InvalidCase(7);

    public bool IsT8 => caseIndex == 9;

    public T8 AsT8 => caseIndex == 9
        ? value8
        : throw InvalidCase(8);

    public bool IsT9 => caseIndex == 10;

    public T9 AsT9 => caseIndex == 10
        ? value9
        : throw InvalidCase(9);

    public bool IsT10 => caseIndex == 11;

    public T10 AsT10 => caseIndex == 11
        ? value10
        : throw InvalidCase(10);

    public bool IsT11 => caseIndex == 12;

    public T11 AsT11 => caseIndex == 12
        ? value11
        : throw InvalidCase(11);

    public bool IsT12 => caseIndex == 13;

    public T12 AsT12 => caseIndex == 13
        ? value12
        : throw InvalidCase(12);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12> FromT0(T0 value) =>
        new(1, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12> FromT1(T1 value) =>
        new(2, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12> FromT2(T2 value) =>
        new(3, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12> FromT3(T3 value) =>
        new(4, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12> FromT4(T4 value) =>
        new(5, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12> FromT5(T5 value) =>
        new(6, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12> FromT6(T6 value) =>
        new(7, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12> FromT7(T7 value) =>
        new(8, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12> FromT8(T8 value) =>
        new(9, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12> FromT9(T9 value) =>
        new(10, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12> FromT10(T10 value) =>
        new(11, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12> FromT11(T11 value) =>
        new(12, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12> FromT12(T12 value) =>
        new(13, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value);

    public TResult Match<TResult>(
        Func<T0, TResult> onT0,
        Func<T1, TResult> onT1,
        Func<T2, TResult> onT2,
        Func<T3, TResult> onT3,
        Func<T4, TResult> onT4,
        Func<T5, TResult> onT5,
        Func<T6, TResult> onT6,
        Func<T7, TResult> onT7,
        Func<T8, TResult> onT8,
        Func<T9, TResult> onT9,
        Func<T10, TResult> onT10,
        Func<T11, TResult> onT11,
        Func<T12, TResult> onT12)
    {
        ArgumentNullException.ThrowIfNull(onT0);
        ArgumentNullException.ThrowIfNull(onT1);
        ArgumentNullException.ThrowIfNull(onT2);
        ArgumentNullException.ThrowIfNull(onT3);
        ArgumentNullException.ThrowIfNull(onT4);
        ArgumentNullException.ThrowIfNull(onT5);
        ArgumentNullException.ThrowIfNull(onT6);
        ArgumentNullException.ThrowIfNull(onT7);
        ArgumentNullException.ThrowIfNull(onT8);
        ArgumentNullException.ThrowIfNull(onT9);
        ArgumentNullException.ThrowIfNull(onT10);
        ArgumentNullException.ThrowIfNull(onT11);
        ArgumentNullException.ThrowIfNull(onT12);
        return caseIndex switch
        {
            1 => onT0(value0),
            2 => onT1(value1),
            3 => onT2(value2),
            4 => onT3(value3),
            5 => onT4(value4),
            6 => onT5(value5),
            7 => onT6(value6),
            8 => onT7(value7),
            9 => onT8(value8),
            10 => onT9(value9),
            11 => onT10(value10),
            12 => onT11(value11),
            13 => onT12(value12),
            _ => throw InvalidCaseForOperation(),
        };
    }

    public void Switch(
        Action<T0> onT0,
        Action<T1> onT1,
        Action<T2> onT2,
        Action<T3> onT3,
        Action<T4> onT4,
        Action<T5> onT5,
        Action<T6> onT6,
        Action<T7> onT7,
        Action<T8> onT8,
        Action<T9> onT9,
        Action<T10> onT10,
        Action<T11> onT11,
        Action<T12> onT12)
    {
        ArgumentNullException.ThrowIfNull(onT0);
        ArgumentNullException.ThrowIfNull(onT1);
        ArgumentNullException.ThrowIfNull(onT2);
        ArgumentNullException.ThrowIfNull(onT3);
        ArgumentNullException.ThrowIfNull(onT4);
        ArgumentNullException.ThrowIfNull(onT5);
        ArgumentNullException.ThrowIfNull(onT6);
        ArgumentNullException.ThrowIfNull(onT7);
        ArgumentNullException.ThrowIfNull(onT8);
        ArgumentNullException.ThrowIfNull(onT9);
        ArgumentNullException.ThrowIfNull(onT10);
        ArgumentNullException.ThrowIfNull(onT11);
        ArgumentNullException.ThrowIfNull(onT12);
        switch (caseIndex)
        {
            case 1:
                onT0(value0);
                return;
            case 2:
                onT1(value1);
                return;
            case 3:
                onT2(value2);
                return;
            case 4:
                onT3(value3);
                return;
            case 5:
                onT4(value4);
                return;
            case 6:
                onT5(value5);
                return;
            case 7:
                onT6(value6);
                return;
            case 8:
                onT7(value7);
                return;
            case 9:
                onT8(value8);
                return;
            case 10:
                onT9(value9);
                return;
            case 11:
                onT10(value10);
                return;
            case 12:
                onT11(value11);
                return;
            case 13:
                onT12(value12);
                return;
            default:
                throw InvalidCaseForOperation();
        }
    }

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12>(T0 value) =>
        FromT0(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12>(T1 value) =>
        FromT1(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12>(T2 value) =>
        FromT2(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12>(T3 value) =>
        FromT3(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12>(T4 value) =>
        FromT4(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12>(T5 value) =>
        FromT5(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12>(T6 value) =>
        FromT6(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12>(T7 value) =>
        FromT7(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12>(T8 value) =>
        FromT8(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12>(T9 value) =>
        FromT9(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12>(T10 value) =>
        FromT10(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12>(T11 value) =>
        FromT11(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12>(T12 value) =>
        FromT12(value);

    public bool Equals(BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12> other) =>
        caseIndex == other.caseIndex
        && caseIndex switch
        {
            0 => true,
            1 => EqualityComparer<T0>.Default.Equals(value0, other.value0),
            2 => EqualityComparer<T1>.Default.Equals(value1, other.value1),
            3 => EqualityComparer<T2>.Default.Equals(value2, other.value2),
            4 => EqualityComparer<T3>.Default.Equals(value3, other.value3),
            5 => EqualityComparer<T4>.Default.Equals(value4, other.value4),
            6 => EqualityComparer<T5>.Default.Equals(value5, other.value5),
            7 => EqualityComparer<T6>.Default.Equals(value6, other.value6),
            8 => EqualityComparer<T7>.Default.Equals(value7, other.value7),
            9 => EqualityComparer<T8>.Default.Equals(value8, other.value8),
            10 => EqualityComparer<T9>.Default.Equals(value9, other.value9),
            11 => EqualityComparer<T10>.Default.Equals(value10, other.value10),
            12 => EqualityComparer<T11>.Default.Equals(value11, other.value11),
            13 => EqualityComparer<T12>.Default.Equals(value12, other.value12),
            _ => false,
        };

    public override bool Equals(object? obj) =>
        obj is BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12> other && Equals(other);

    public override int GetHashCode() =>
        caseIndex switch
        {
            0 => 0,
            1 => HashCode.Combine(1, EqualityComparer<T0>.Default.GetHashCode(value0!)),
            2 => HashCode.Combine(2, EqualityComparer<T1>.Default.GetHashCode(value1!)),
            3 => HashCode.Combine(3, EqualityComparer<T2>.Default.GetHashCode(value2!)),
            4 => HashCode.Combine(4, EqualityComparer<T3>.Default.GetHashCode(value3!)),
            5 => HashCode.Combine(5, EqualityComparer<T4>.Default.GetHashCode(value4!)),
            6 => HashCode.Combine(6, EqualityComparer<T5>.Default.GetHashCode(value5!)),
            7 => HashCode.Combine(7, EqualityComparer<T6>.Default.GetHashCode(value6!)),
            8 => HashCode.Combine(8, EqualityComparer<T7>.Default.GetHashCode(value7!)),
            9 => HashCode.Combine(9, EqualityComparer<T8>.Default.GetHashCode(value8!)),
            10 => HashCode.Combine(10, EqualityComparer<T9>.Default.GetHashCode(value9!)),
            11 => HashCode.Combine(11, EqualityComparer<T10>.Default.GetHashCode(value10!)),
            12 => HashCode.Combine(12, EqualityComparer<T11>.Default.GetHashCode(value11!)),
            13 => HashCode.Combine(13, EqualityComparer<T12>.Default.GetHashCode(value12!)),
            _ => 0,
        };

    public static bool operator ==(BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12> left, BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12> right) =>
        left.Equals(right);

    public static bool operator !=(BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12> left, BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12> right) =>
        !left.Equals(right);

    internal int ActiveCaseForCodec => caseIndex switch
    {
        1 => 0,
        2 => 1,
        3 => 2,
        4 => 3,
        5 => 4,
        6 => 5,
        7 => 6,
        8 => 7,
        9 => 8,
        10 => 9,
        11 => 10,
        12 => 11,
        13 => 12,
        _ => throw InvalidCaseForOperation(),
    };

    internal object? ValueForCodec => caseIndex switch
    {
        1 => value0,
        2 => value1,
        3 => value2,
        4 => value3,
        5 => value4,
        6 => value5,
        7 => value6,
        8 => value7,
        9 => value8,
        10 => value9,
        11 => value10,
        12 => value11,
        13 => value12,
        _ => throw InvalidCaseForOperation(),
    };

    private InvalidOperationException InvalidCase(int requested) =>
        new(
            caseIndex == 0
                ? "The BAML union is uninitialized."
                : $"The BAML union does not contain T{requested}.");

    private InvalidOperationException InvalidCaseForOperation() =>
        new("The BAML union is uninitialized.");
}

public readonly struct BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13> : IEquatable<BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13>>
{
    private readonly byte caseIndex;
    private readonly T0 value0;
    private readonly T1 value1;
    private readonly T2 value2;
    private readonly T3 value3;
    private readonly T4 value4;
    private readonly T5 value5;
    private readonly T6 value6;
    private readonly T7 value7;
    private readonly T8 value8;
    private readonly T9 value9;
    private readonly T10 value10;
    private readonly T11 value11;
    private readonly T12 value12;
    private readonly T13 value13;

    private BamlUnion(byte caseIndex, T0 value0, T1 value1, T2 value2, T3 value3, T4 value4, T5 value5, T6 value6, T7 value7, T8 value8, T9 value9, T10 value10, T11 value11, T12 value12, T13 value13)
    {
        this.caseIndex = caseIndex;
        this.value0 = value0;
        this.value1 = value1;
        this.value2 = value2;
        this.value3 = value3;
        this.value4 = value4;
        this.value5 = value5;
        this.value6 = value6;
        this.value7 = value7;
        this.value8 = value8;
        this.value9 = value9;
        this.value10 = value10;
        this.value11 = value11;
        this.value12 = value12;
        this.value13 = value13;
    }

    public bool IsT0 => caseIndex == 1;

    public T0 AsT0 => caseIndex == 1
        ? value0
        : throw InvalidCase(0);

    public bool IsT1 => caseIndex == 2;

    public T1 AsT1 => caseIndex == 2
        ? value1
        : throw InvalidCase(1);

    public bool IsT2 => caseIndex == 3;

    public T2 AsT2 => caseIndex == 3
        ? value2
        : throw InvalidCase(2);

    public bool IsT3 => caseIndex == 4;

    public T3 AsT3 => caseIndex == 4
        ? value3
        : throw InvalidCase(3);

    public bool IsT4 => caseIndex == 5;

    public T4 AsT4 => caseIndex == 5
        ? value4
        : throw InvalidCase(4);

    public bool IsT5 => caseIndex == 6;

    public T5 AsT5 => caseIndex == 6
        ? value5
        : throw InvalidCase(5);

    public bool IsT6 => caseIndex == 7;

    public T6 AsT6 => caseIndex == 7
        ? value6
        : throw InvalidCase(6);

    public bool IsT7 => caseIndex == 8;

    public T7 AsT7 => caseIndex == 8
        ? value7
        : throw InvalidCase(7);

    public bool IsT8 => caseIndex == 9;

    public T8 AsT8 => caseIndex == 9
        ? value8
        : throw InvalidCase(8);

    public bool IsT9 => caseIndex == 10;

    public T9 AsT9 => caseIndex == 10
        ? value9
        : throw InvalidCase(9);

    public bool IsT10 => caseIndex == 11;

    public T10 AsT10 => caseIndex == 11
        ? value10
        : throw InvalidCase(10);

    public bool IsT11 => caseIndex == 12;

    public T11 AsT11 => caseIndex == 12
        ? value11
        : throw InvalidCase(11);

    public bool IsT12 => caseIndex == 13;

    public T12 AsT12 => caseIndex == 13
        ? value12
        : throw InvalidCase(12);

    public bool IsT13 => caseIndex == 14;

    public T13 AsT13 => caseIndex == 14
        ? value13
        : throw InvalidCase(13);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13> FromT0(T0 value) =>
        new(1, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13> FromT1(T1 value) =>
        new(2, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13> FromT2(T2 value) =>
        new(3, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13> FromT3(T3 value) =>
        new(4, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13> FromT4(T4 value) =>
        new(5, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13> FromT5(T5 value) =>
        new(6, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13> FromT6(T6 value) =>
        new(7, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13> FromT7(T7 value) =>
        new(8, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13> FromT8(T8 value) =>
        new(9, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13> FromT9(T9 value) =>
        new(10, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13> FromT10(T10 value) =>
        new(11, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13> FromT11(T11 value) =>
        new(12, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13> FromT12(T12 value) =>
        new(13, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13> FromT13(T13 value) =>
        new(14, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value);

    public TResult Match<TResult>(
        Func<T0, TResult> onT0,
        Func<T1, TResult> onT1,
        Func<T2, TResult> onT2,
        Func<T3, TResult> onT3,
        Func<T4, TResult> onT4,
        Func<T5, TResult> onT5,
        Func<T6, TResult> onT6,
        Func<T7, TResult> onT7,
        Func<T8, TResult> onT8,
        Func<T9, TResult> onT9,
        Func<T10, TResult> onT10,
        Func<T11, TResult> onT11,
        Func<T12, TResult> onT12,
        Func<T13, TResult> onT13)
    {
        ArgumentNullException.ThrowIfNull(onT0);
        ArgumentNullException.ThrowIfNull(onT1);
        ArgumentNullException.ThrowIfNull(onT2);
        ArgumentNullException.ThrowIfNull(onT3);
        ArgumentNullException.ThrowIfNull(onT4);
        ArgumentNullException.ThrowIfNull(onT5);
        ArgumentNullException.ThrowIfNull(onT6);
        ArgumentNullException.ThrowIfNull(onT7);
        ArgumentNullException.ThrowIfNull(onT8);
        ArgumentNullException.ThrowIfNull(onT9);
        ArgumentNullException.ThrowIfNull(onT10);
        ArgumentNullException.ThrowIfNull(onT11);
        ArgumentNullException.ThrowIfNull(onT12);
        ArgumentNullException.ThrowIfNull(onT13);
        return caseIndex switch
        {
            1 => onT0(value0),
            2 => onT1(value1),
            3 => onT2(value2),
            4 => onT3(value3),
            5 => onT4(value4),
            6 => onT5(value5),
            7 => onT6(value6),
            8 => onT7(value7),
            9 => onT8(value8),
            10 => onT9(value9),
            11 => onT10(value10),
            12 => onT11(value11),
            13 => onT12(value12),
            14 => onT13(value13),
            _ => throw InvalidCaseForOperation(),
        };
    }

    public void Switch(
        Action<T0> onT0,
        Action<T1> onT1,
        Action<T2> onT2,
        Action<T3> onT3,
        Action<T4> onT4,
        Action<T5> onT5,
        Action<T6> onT6,
        Action<T7> onT7,
        Action<T8> onT8,
        Action<T9> onT9,
        Action<T10> onT10,
        Action<T11> onT11,
        Action<T12> onT12,
        Action<T13> onT13)
    {
        ArgumentNullException.ThrowIfNull(onT0);
        ArgumentNullException.ThrowIfNull(onT1);
        ArgumentNullException.ThrowIfNull(onT2);
        ArgumentNullException.ThrowIfNull(onT3);
        ArgumentNullException.ThrowIfNull(onT4);
        ArgumentNullException.ThrowIfNull(onT5);
        ArgumentNullException.ThrowIfNull(onT6);
        ArgumentNullException.ThrowIfNull(onT7);
        ArgumentNullException.ThrowIfNull(onT8);
        ArgumentNullException.ThrowIfNull(onT9);
        ArgumentNullException.ThrowIfNull(onT10);
        ArgumentNullException.ThrowIfNull(onT11);
        ArgumentNullException.ThrowIfNull(onT12);
        ArgumentNullException.ThrowIfNull(onT13);
        switch (caseIndex)
        {
            case 1:
                onT0(value0);
                return;
            case 2:
                onT1(value1);
                return;
            case 3:
                onT2(value2);
                return;
            case 4:
                onT3(value3);
                return;
            case 5:
                onT4(value4);
                return;
            case 6:
                onT5(value5);
                return;
            case 7:
                onT6(value6);
                return;
            case 8:
                onT7(value7);
                return;
            case 9:
                onT8(value8);
                return;
            case 10:
                onT9(value9);
                return;
            case 11:
                onT10(value10);
                return;
            case 12:
                onT11(value11);
                return;
            case 13:
                onT12(value12);
                return;
            case 14:
                onT13(value13);
                return;
            default:
                throw InvalidCaseForOperation();
        }
    }

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13>(T0 value) =>
        FromT0(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13>(T1 value) =>
        FromT1(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13>(T2 value) =>
        FromT2(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13>(T3 value) =>
        FromT3(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13>(T4 value) =>
        FromT4(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13>(T5 value) =>
        FromT5(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13>(T6 value) =>
        FromT6(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13>(T7 value) =>
        FromT7(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13>(T8 value) =>
        FromT8(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13>(T9 value) =>
        FromT9(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13>(T10 value) =>
        FromT10(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13>(T11 value) =>
        FromT11(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13>(T12 value) =>
        FromT12(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13>(T13 value) =>
        FromT13(value);

    public bool Equals(BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13> other) =>
        caseIndex == other.caseIndex
        && caseIndex switch
        {
            0 => true,
            1 => EqualityComparer<T0>.Default.Equals(value0, other.value0),
            2 => EqualityComparer<T1>.Default.Equals(value1, other.value1),
            3 => EqualityComparer<T2>.Default.Equals(value2, other.value2),
            4 => EqualityComparer<T3>.Default.Equals(value3, other.value3),
            5 => EqualityComparer<T4>.Default.Equals(value4, other.value4),
            6 => EqualityComparer<T5>.Default.Equals(value5, other.value5),
            7 => EqualityComparer<T6>.Default.Equals(value6, other.value6),
            8 => EqualityComparer<T7>.Default.Equals(value7, other.value7),
            9 => EqualityComparer<T8>.Default.Equals(value8, other.value8),
            10 => EqualityComparer<T9>.Default.Equals(value9, other.value9),
            11 => EqualityComparer<T10>.Default.Equals(value10, other.value10),
            12 => EqualityComparer<T11>.Default.Equals(value11, other.value11),
            13 => EqualityComparer<T12>.Default.Equals(value12, other.value12),
            14 => EqualityComparer<T13>.Default.Equals(value13, other.value13),
            _ => false,
        };

    public override bool Equals(object? obj) =>
        obj is BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13> other && Equals(other);

    public override int GetHashCode() =>
        caseIndex switch
        {
            0 => 0,
            1 => HashCode.Combine(1, EqualityComparer<T0>.Default.GetHashCode(value0!)),
            2 => HashCode.Combine(2, EqualityComparer<T1>.Default.GetHashCode(value1!)),
            3 => HashCode.Combine(3, EqualityComparer<T2>.Default.GetHashCode(value2!)),
            4 => HashCode.Combine(4, EqualityComparer<T3>.Default.GetHashCode(value3!)),
            5 => HashCode.Combine(5, EqualityComparer<T4>.Default.GetHashCode(value4!)),
            6 => HashCode.Combine(6, EqualityComparer<T5>.Default.GetHashCode(value5!)),
            7 => HashCode.Combine(7, EqualityComparer<T6>.Default.GetHashCode(value6!)),
            8 => HashCode.Combine(8, EqualityComparer<T7>.Default.GetHashCode(value7!)),
            9 => HashCode.Combine(9, EqualityComparer<T8>.Default.GetHashCode(value8!)),
            10 => HashCode.Combine(10, EqualityComparer<T9>.Default.GetHashCode(value9!)),
            11 => HashCode.Combine(11, EqualityComparer<T10>.Default.GetHashCode(value10!)),
            12 => HashCode.Combine(12, EqualityComparer<T11>.Default.GetHashCode(value11!)),
            13 => HashCode.Combine(13, EqualityComparer<T12>.Default.GetHashCode(value12!)),
            14 => HashCode.Combine(14, EqualityComparer<T13>.Default.GetHashCode(value13!)),
            _ => 0,
        };

    public static bool operator ==(BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13> left, BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13> right) =>
        left.Equals(right);

    public static bool operator !=(BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13> left, BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13> right) =>
        !left.Equals(right);

    internal int ActiveCaseForCodec => caseIndex switch
    {
        1 => 0,
        2 => 1,
        3 => 2,
        4 => 3,
        5 => 4,
        6 => 5,
        7 => 6,
        8 => 7,
        9 => 8,
        10 => 9,
        11 => 10,
        12 => 11,
        13 => 12,
        14 => 13,
        _ => throw InvalidCaseForOperation(),
    };

    internal object? ValueForCodec => caseIndex switch
    {
        1 => value0,
        2 => value1,
        3 => value2,
        4 => value3,
        5 => value4,
        6 => value5,
        7 => value6,
        8 => value7,
        9 => value8,
        10 => value9,
        11 => value10,
        12 => value11,
        13 => value12,
        14 => value13,
        _ => throw InvalidCaseForOperation(),
    };

    private InvalidOperationException InvalidCase(int requested) =>
        new(
            caseIndex == 0
                ? "The BAML union is uninitialized."
                : $"The BAML union does not contain T{requested}.");

    private InvalidOperationException InvalidCaseForOperation() =>
        new("The BAML union is uninitialized.");
}

public readonly struct BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14> : IEquatable<BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14>>
{
    private readonly byte caseIndex;
    private readonly T0 value0;
    private readonly T1 value1;
    private readonly T2 value2;
    private readonly T3 value3;
    private readonly T4 value4;
    private readonly T5 value5;
    private readonly T6 value6;
    private readonly T7 value7;
    private readonly T8 value8;
    private readonly T9 value9;
    private readonly T10 value10;
    private readonly T11 value11;
    private readonly T12 value12;
    private readonly T13 value13;
    private readonly T14 value14;

    private BamlUnion(byte caseIndex, T0 value0, T1 value1, T2 value2, T3 value3, T4 value4, T5 value5, T6 value6, T7 value7, T8 value8, T9 value9, T10 value10, T11 value11, T12 value12, T13 value13, T14 value14)
    {
        this.caseIndex = caseIndex;
        this.value0 = value0;
        this.value1 = value1;
        this.value2 = value2;
        this.value3 = value3;
        this.value4 = value4;
        this.value5 = value5;
        this.value6 = value6;
        this.value7 = value7;
        this.value8 = value8;
        this.value9 = value9;
        this.value10 = value10;
        this.value11 = value11;
        this.value12 = value12;
        this.value13 = value13;
        this.value14 = value14;
    }

    public bool IsT0 => caseIndex == 1;

    public T0 AsT0 => caseIndex == 1
        ? value0
        : throw InvalidCase(0);

    public bool IsT1 => caseIndex == 2;

    public T1 AsT1 => caseIndex == 2
        ? value1
        : throw InvalidCase(1);

    public bool IsT2 => caseIndex == 3;

    public T2 AsT2 => caseIndex == 3
        ? value2
        : throw InvalidCase(2);

    public bool IsT3 => caseIndex == 4;

    public T3 AsT3 => caseIndex == 4
        ? value3
        : throw InvalidCase(3);

    public bool IsT4 => caseIndex == 5;

    public T4 AsT4 => caseIndex == 5
        ? value4
        : throw InvalidCase(4);

    public bool IsT5 => caseIndex == 6;

    public T5 AsT5 => caseIndex == 6
        ? value5
        : throw InvalidCase(5);

    public bool IsT6 => caseIndex == 7;

    public T6 AsT6 => caseIndex == 7
        ? value6
        : throw InvalidCase(6);

    public bool IsT7 => caseIndex == 8;

    public T7 AsT7 => caseIndex == 8
        ? value7
        : throw InvalidCase(7);

    public bool IsT8 => caseIndex == 9;

    public T8 AsT8 => caseIndex == 9
        ? value8
        : throw InvalidCase(8);

    public bool IsT9 => caseIndex == 10;

    public T9 AsT9 => caseIndex == 10
        ? value9
        : throw InvalidCase(9);

    public bool IsT10 => caseIndex == 11;

    public T10 AsT10 => caseIndex == 11
        ? value10
        : throw InvalidCase(10);

    public bool IsT11 => caseIndex == 12;

    public T11 AsT11 => caseIndex == 12
        ? value11
        : throw InvalidCase(11);

    public bool IsT12 => caseIndex == 13;

    public T12 AsT12 => caseIndex == 13
        ? value12
        : throw InvalidCase(12);

    public bool IsT13 => caseIndex == 14;

    public T13 AsT13 => caseIndex == 14
        ? value13
        : throw InvalidCase(13);

    public bool IsT14 => caseIndex == 15;

    public T14 AsT14 => caseIndex == 15
        ? value14
        : throw InvalidCase(14);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14> FromT0(T0 value) =>
        new(1, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14> FromT1(T1 value) =>
        new(2, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14> FromT2(T2 value) =>
        new(3, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14> FromT3(T3 value) =>
        new(4, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14> FromT4(T4 value) =>
        new(5, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14> FromT5(T5 value) =>
        new(6, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14> FromT6(T6 value) =>
        new(7, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14> FromT7(T7 value) =>
        new(8, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14> FromT8(T8 value) =>
        new(9, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14> FromT9(T9 value) =>
        new(10, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14> FromT10(T10 value) =>
        new(11, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14> FromT11(T11 value) =>
        new(12, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14> FromT12(T12 value) =>
        new(13, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14> FromT13(T13 value) =>
        new(14, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14> FromT14(T14 value) =>
        new(15, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value);

    public TResult Match<TResult>(
        Func<T0, TResult> onT0,
        Func<T1, TResult> onT1,
        Func<T2, TResult> onT2,
        Func<T3, TResult> onT3,
        Func<T4, TResult> onT4,
        Func<T5, TResult> onT5,
        Func<T6, TResult> onT6,
        Func<T7, TResult> onT7,
        Func<T8, TResult> onT8,
        Func<T9, TResult> onT9,
        Func<T10, TResult> onT10,
        Func<T11, TResult> onT11,
        Func<T12, TResult> onT12,
        Func<T13, TResult> onT13,
        Func<T14, TResult> onT14)
    {
        ArgumentNullException.ThrowIfNull(onT0);
        ArgumentNullException.ThrowIfNull(onT1);
        ArgumentNullException.ThrowIfNull(onT2);
        ArgumentNullException.ThrowIfNull(onT3);
        ArgumentNullException.ThrowIfNull(onT4);
        ArgumentNullException.ThrowIfNull(onT5);
        ArgumentNullException.ThrowIfNull(onT6);
        ArgumentNullException.ThrowIfNull(onT7);
        ArgumentNullException.ThrowIfNull(onT8);
        ArgumentNullException.ThrowIfNull(onT9);
        ArgumentNullException.ThrowIfNull(onT10);
        ArgumentNullException.ThrowIfNull(onT11);
        ArgumentNullException.ThrowIfNull(onT12);
        ArgumentNullException.ThrowIfNull(onT13);
        ArgumentNullException.ThrowIfNull(onT14);
        return caseIndex switch
        {
            1 => onT0(value0),
            2 => onT1(value1),
            3 => onT2(value2),
            4 => onT3(value3),
            5 => onT4(value4),
            6 => onT5(value5),
            7 => onT6(value6),
            8 => onT7(value7),
            9 => onT8(value8),
            10 => onT9(value9),
            11 => onT10(value10),
            12 => onT11(value11),
            13 => onT12(value12),
            14 => onT13(value13),
            15 => onT14(value14),
            _ => throw InvalidCaseForOperation(),
        };
    }

    public void Switch(
        Action<T0> onT0,
        Action<T1> onT1,
        Action<T2> onT2,
        Action<T3> onT3,
        Action<T4> onT4,
        Action<T5> onT5,
        Action<T6> onT6,
        Action<T7> onT7,
        Action<T8> onT8,
        Action<T9> onT9,
        Action<T10> onT10,
        Action<T11> onT11,
        Action<T12> onT12,
        Action<T13> onT13,
        Action<T14> onT14)
    {
        ArgumentNullException.ThrowIfNull(onT0);
        ArgumentNullException.ThrowIfNull(onT1);
        ArgumentNullException.ThrowIfNull(onT2);
        ArgumentNullException.ThrowIfNull(onT3);
        ArgumentNullException.ThrowIfNull(onT4);
        ArgumentNullException.ThrowIfNull(onT5);
        ArgumentNullException.ThrowIfNull(onT6);
        ArgumentNullException.ThrowIfNull(onT7);
        ArgumentNullException.ThrowIfNull(onT8);
        ArgumentNullException.ThrowIfNull(onT9);
        ArgumentNullException.ThrowIfNull(onT10);
        ArgumentNullException.ThrowIfNull(onT11);
        ArgumentNullException.ThrowIfNull(onT12);
        ArgumentNullException.ThrowIfNull(onT13);
        ArgumentNullException.ThrowIfNull(onT14);
        switch (caseIndex)
        {
            case 1:
                onT0(value0);
                return;
            case 2:
                onT1(value1);
                return;
            case 3:
                onT2(value2);
                return;
            case 4:
                onT3(value3);
                return;
            case 5:
                onT4(value4);
                return;
            case 6:
                onT5(value5);
                return;
            case 7:
                onT6(value6);
                return;
            case 8:
                onT7(value7);
                return;
            case 9:
                onT8(value8);
                return;
            case 10:
                onT9(value9);
                return;
            case 11:
                onT10(value10);
                return;
            case 12:
                onT11(value11);
                return;
            case 13:
                onT12(value12);
                return;
            case 14:
                onT13(value13);
                return;
            case 15:
                onT14(value14);
                return;
            default:
                throw InvalidCaseForOperation();
        }
    }

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14>(T0 value) =>
        FromT0(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14>(T1 value) =>
        FromT1(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14>(T2 value) =>
        FromT2(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14>(T3 value) =>
        FromT3(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14>(T4 value) =>
        FromT4(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14>(T5 value) =>
        FromT5(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14>(T6 value) =>
        FromT6(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14>(T7 value) =>
        FromT7(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14>(T8 value) =>
        FromT8(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14>(T9 value) =>
        FromT9(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14>(T10 value) =>
        FromT10(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14>(T11 value) =>
        FromT11(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14>(T12 value) =>
        FromT12(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14>(T13 value) =>
        FromT13(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14>(T14 value) =>
        FromT14(value);

    public bool Equals(BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14> other) =>
        caseIndex == other.caseIndex
        && caseIndex switch
        {
            0 => true,
            1 => EqualityComparer<T0>.Default.Equals(value0, other.value0),
            2 => EqualityComparer<T1>.Default.Equals(value1, other.value1),
            3 => EqualityComparer<T2>.Default.Equals(value2, other.value2),
            4 => EqualityComparer<T3>.Default.Equals(value3, other.value3),
            5 => EqualityComparer<T4>.Default.Equals(value4, other.value4),
            6 => EqualityComparer<T5>.Default.Equals(value5, other.value5),
            7 => EqualityComparer<T6>.Default.Equals(value6, other.value6),
            8 => EqualityComparer<T7>.Default.Equals(value7, other.value7),
            9 => EqualityComparer<T8>.Default.Equals(value8, other.value8),
            10 => EqualityComparer<T9>.Default.Equals(value9, other.value9),
            11 => EqualityComparer<T10>.Default.Equals(value10, other.value10),
            12 => EqualityComparer<T11>.Default.Equals(value11, other.value11),
            13 => EqualityComparer<T12>.Default.Equals(value12, other.value12),
            14 => EqualityComparer<T13>.Default.Equals(value13, other.value13),
            15 => EqualityComparer<T14>.Default.Equals(value14, other.value14),
            _ => false,
        };

    public override bool Equals(object? obj) =>
        obj is BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14> other && Equals(other);

    public override int GetHashCode() =>
        caseIndex switch
        {
            0 => 0,
            1 => HashCode.Combine(1, EqualityComparer<T0>.Default.GetHashCode(value0!)),
            2 => HashCode.Combine(2, EqualityComparer<T1>.Default.GetHashCode(value1!)),
            3 => HashCode.Combine(3, EqualityComparer<T2>.Default.GetHashCode(value2!)),
            4 => HashCode.Combine(4, EqualityComparer<T3>.Default.GetHashCode(value3!)),
            5 => HashCode.Combine(5, EqualityComparer<T4>.Default.GetHashCode(value4!)),
            6 => HashCode.Combine(6, EqualityComparer<T5>.Default.GetHashCode(value5!)),
            7 => HashCode.Combine(7, EqualityComparer<T6>.Default.GetHashCode(value6!)),
            8 => HashCode.Combine(8, EqualityComparer<T7>.Default.GetHashCode(value7!)),
            9 => HashCode.Combine(9, EqualityComparer<T8>.Default.GetHashCode(value8!)),
            10 => HashCode.Combine(10, EqualityComparer<T9>.Default.GetHashCode(value9!)),
            11 => HashCode.Combine(11, EqualityComparer<T10>.Default.GetHashCode(value10!)),
            12 => HashCode.Combine(12, EqualityComparer<T11>.Default.GetHashCode(value11!)),
            13 => HashCode.Combine(13, EqualityComparer<T12>.Default.GetHashCode(value12!)),
            14 => HashCode.Combine(14, EqualityComparer<T13>.Default.GetHashCode(value13!)),
            15 => HashCode.Combine(15, EqualityComparer<T14>.Default.GetHashCode(value14!)),
            _ => 0,
        };

    public static bool operator ==(BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14> left, BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14> right) =>
        left.Equals(right);

    public static bool operator !=(BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14> left, BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14> right) =>
        !left.Equals(right);

    internal int ActiveCaseForCodec => caseIndex switch
    {
        1 => 0,
        2 => 1,
        3 => 2,
        4 => 3,
        5 => 4,
        6 => 5,
        7 => 6,
        8 => 7,
        9 => 8,
        10 => 9,
        11 => 10,
        12 => 11,
        13 => 12,
        14 => 13,
        15 => 14,
        _ => throw InvalidCaseForOperation(),
    };

    internal object? ValueForCodec => caseIndex switch
    {
        1 => value0,
        2 => value1,
        3 => value2,
        4 => value3,
        5 => value4,
        6 => value5,
        7 => value6,
        8 => value7,
        9 => value8,
        10 => value9,
        11 => value10,
        12 => value11,
        13 => value12,
        14 => value13,
        15 => value14,
        _ => throw InvalidCaseForOperation(),
    };

    private InvalidOperationException InvalidCase(int requested) =>
        new(
            caseIndex == 0
                ? "The BAML union is uninitialized."
                : $"The BAML union does not contain T{requested}.");

    private InvalidOperationException InvalidCaseForOperation() =>
        new("The BAML union is uninitialized.");
}

public readonly struct BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15> : IEquatable<BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15>>
{
    private readonly byte caseIndex;
    private readonly T0 value0;
    private readonly T1 value1;
    private readonly T2 value2;
    private readonly T3 value3;
    private readonly T4 value4;
    private readonly T5 value5;
    private readonly T6 value6;
    private readonly T7 value7;
    private readonly T8 value8;
    private readonly T9 value9;
    private readonly T10 value10;
    private readonly T11 value11;
    private readonly T12 value12;
    private readonly T13 value13;
    private readonly T14 value14;
    private readonly T15 value15;

    private BamlUnion(byte caseIndex, T0 value0, T1 value1, T2 value2, T3 value3, T4 value4, T5 value5, T6 value6, T7 value7, T8 value8, T9 value9, T10 value10, T11 value11, T12 value12, T13 value13, T14 value14, T15 value15)
    {
        this.caseIndex = caseIndex;
        this.value0 = value0;
        this.value1 = value1;
        this.value2 = value2;
        this.value3 = value3;
        this.value4 = value4;
        this.value5 = value5;
        this.value6 = value6;
        this.value7 = value7;
        this.value8 = value8;
        this.value9 = value9;
        this.value10 = value10;
        this.value11 = value11;
        this.value12 = value12;
        this.value13 = value13;
        this.value14 = value14;
        this.value15 = value15;
    }

    public bool IsT0 => caseIndex == 1;

    public T0 AsT0 => caseIndex == 1
        ? value0
        : throw InvalidCase(0);

    public bool IsT1 => caseIndex == 2;

    public T1 AsT1 => caseIndex == 2
        ? value1
        : throw InvalidCase(1);

    public bool IsT2 => caseIndex == 3;

    public T2 AsT2 => caseIndex == 3
        ? value2
        : throw InvalidCase(2);

    public bool IsT3 => caseIndex == 4;

    public T3 AsT3 => caseIndex == 4
        ? value3
        : throw InvalidCase(3);

    public bool IsT4 => caseIndex == 5;

    public T4 AsT4 => caseIndex == 5
        ? value4
        : throw InvalidCase(4);

    public bool IsT5 => caseIndex == 6;

    public T5 AsT5 => caseIndex == 6
        ? value5
        : throw InvalidCase(5);

    public bool IsT6 => caseIndex == 7;

    public T6 AsT6 => caseIndex == 7
        ? value6
        : throw InvalidCase(6);

    public bool IsT7 => caseIndex == 8;

    public T7 AsT7 => caseIndex == 8
        ? value7
        : throw InvalidCase(7);

    public bool IsT8 => caseIndex == 9;

    public T8 AsT8 => caseIndex == 9
        ? value8
        : throw InvalidCase(8);

    public bool IsT9 => caseIndex == 10;

    public T9 AsT9 => caseIndex == 10
        ? value9
        : throw InvalidCase(9);

    public bool IsT10 => caseIndex == 11;

    public T10 AsT10 => caseIndex == 11
        ? value10
        : throw InvalidCase(10);

    public bool IsT11 => caseIndex == 12;

    public T11 AsT11 => caseIndex == 12
        ? value11
        : throw InvalidCase(11);

    public bool IsT12 => caseIndex == 13;

    public T12 AsT12 => caseIndex == 13
        ? value12
        : throw InvalidCase(12);

    public bool IsT13 => caseIndex == 14;

    public T13 AsT13 => caseIndex == 14
        ? value13
        : throw InvalidCase(13);

    public bool IsT14 => caseIndex == 15;

    public T14 AsT14 => caseIndex == 15
        ? value14
        : throw InvalidCase(14);

    public bool IsT15 => caseIndex == 16;

    public T15 AsT15 => caseIndex == 16
        ? value15
        : throw InvalidCase(15);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15> FromT0(T0 value) =>
        new(1, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15> FromT1(T1 value) =>
        new(2, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15> FromT2(T2 value) =>
        new(3, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15> FromT3(T3 value) =>
        new(4, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15> FromT4(T4 value) =>
        new(5, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15> FromT5(T5 value) =>
        new(6, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15> FromT6(T6 value) =>
        new(7, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15> FromT7(T7 value) =>
        new(8, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15> FromT8(T8 value) =>
        new(9, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15> FromT9(T9 value) =>
        new(10, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15> FromT10(T10 value) =>
        new(11, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15> FromT11(T11 value) =>
        new(12, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15> FromT12(T12 value) =>
        new(13, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15> FromT13(T13 value) =>
        new(14, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15> FromT14(T14 value) =>
        new(15, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15> FromT15(T15 value) =>
        new(16, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value);

    public TResult Match<TResult>(
        Func<T0, TResult> onT0,
        Func<T1, TResult> onT1,
        Func<T2, TResult> onT2,
        Func<T3, TResult> onT3,
        Func<T4, TResult> onT4,
        Func<T5, TResult> onT5,
        Func<T6, TResult> onT6,
        Func<T7, TResult> onT7,
        Func<T8, TResult> onT8,
        Func<T9, TResult> onT9,
        Func<T10, TResult> onT10,
        Func<T11, TResult> onT11,
        Func<T12, TResult> onT12,
        Func<T13, TResult> onT13,
        Func<T14, TResult> onT14,
        Func<T15, TResult> onT15)
    {
        ArgumentNullException.ThrowIfNull(onT0);
        ArgumentNullException.ThrowIfNull(onT1);
        ArgumentNullException.ThrowIfNull(onT2);
        ArgumentNullException.ThrowIfNull(onT3);
        ArgumentNullException.ThrowIfNull(onT4);
        ArgumentNullException.ThrowIfNull(onT5);
        ArgumentNullException.ThrowIfNull(onT6);
        ArgumentNullException.ThrowIfNull(onT7);
        ArgumentNullException.ThrowIfNull(onT8);
        ArgumentNullException.ThrowIfNull(onT9);
        ArgumentNullException.ThrowIfNull(onT10);
        ArgumentNullException.ThrowIfNull(onT11);
        ArgumentNullException.ThrowIfNull(onT12);
        ArgumentNullException.ThrowIfNull(onT13);
        ArgumentNullException.ThrowIfNull(onT14);
        ArgumentNullException.ThrowIfNull(onT15);
        return caseIndex switch
        {
            1 => onT0(value0),
            2 => onT1(value1),
            3 => onT2(value2),
            4 => onT3(value3),
            5 => onT4(value4),
            6 => onT5(value5),
            7 => onT6(value6),
            8 => onT7(value7),
            9 => onT8(value8),
            10 => onT9(value9),
            11 => onT10(value10),
            12 => onT11(value11),
            13 => onT12(value12),
            14 => onT13(value13),
            15 => onT14(value14),
            16 => onT15(value15),
            _ => throw InvalidCaseForOperation(),
        };
    }

    public void Switch(
        Action<T0> onT0,
        Action<T1> onT1,
        Action<T2> onT2,
        Action<T3> onT3,
        Action<T4> onT4,
        Action<T5> onT5,
        Action<T6> onT6,
        Action<T7> onT7,
        Action<T8> onT8,
        Action<T9> onT9,
        Action<T10> onT10,
        Action<T11> onT11,
        Action<T12> onT12,
        Action<T13> onT13,
        Action<T14> onT14,
        Action<T15> onT15)
    {
        ArgumentNullException.ThrowIfNull(onT0);
        ArgumentNullException.ThrowIfNull(onT1);
        ArgumentNullException.ThrowIfNull(onT2);
        ArgumentNullException.ThrowIfNull(onT3);
        ArgumentNullException.ThrowIfNull(onT4);
        ArgumentNullException.ThrowIfNull(onT5);
        ArgumentNullException.ThrowIfNull(onT6);
        ArgumentNullException.ThrowIfNull(onT7);
        ArgumentNullException.ThrowIfNull(onT8);
        ArgumentNullException.ThrowIfNull(onT9);
        ArgumentNullException.ThrowIfNull(onT10);
        ArgumentNullException.ThrowIfNull(onT11);
        ArgumentNullException.ThrowIfNull(onT12);
        ArgumentNullException.ThrowIfNull(onT13);
        ArgumentNullException.ThrowIfNull(onT14);
        ArgumentNullException.ThrowIfNull(onT15);
        switch (caseIndex)
        {
            case 1:
                onT0(value0);
                return;
            case 2:
                onT1(value1);
                return;
            case 3:
                onT2(value2);
                return;
            case 4:
                onT3(value3);
                return;
            case 5:
                onT4(value4);
                return;
            case 6:
                onT5(value5);
                return;
            case 7:
                onT6(value6);
                return;
            case 8:
                onT7(value7);
                return;
            case 9:
                onT8(value8);
                return;
            case 10:
                onT9(value9);
                return;
            case 11:
                onT10(value10);
                return;
            case 12:
                onT11(value11);
                return;
            case 13:
                onT12(value12);
                return;
            case 14:
                onT13(value13);
                return;
            case 15:
                onT14(value14);
                return;
            case 16:
                onT15(value15);
                return;
            default:
                throw InvalidCaseForOperation();
        }
    }

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15>(T0 value) =>
        FromT0(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15>(T1 value) =>
        FromT1(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15>(T2 value) =>
        FromT2(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15>(T3 value) =>
        FromT3(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15>(T4 value) =>
        FromT4(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15>(T5 value) =>
        FromT5(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15>(T6 value) =>
        FromT6(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15>(T7 value) =>
        FromT7(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15>(T8 value) =>
        FromT8(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15>(T9 value) =>
        FromT9(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15>(T10 value) =>
        FromT10(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15>(T11 value) =>
        FromT11(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15>(T12 value) =>
        FromT12(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15>(T13 value) =>
        FromT13(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15>(T14 value) =>
        FromT14(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15>(T15 value) =>
        FromT15(value);

    public bool Equals(BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15> other) =>
        caseIndex == other.caseIndex
        && caseIndex switch
        {
            0 => true,
            1 => EqualityComparer<T0>.Default.Equals(value0, other.value0),
            2 => EqualityComparer<T1>.Default.Equals(value1, other.value1),
            3 => EqualityComparer<T2>.Default.Equals(value2, other.value2),
            4 => EqualityComparer<T3>.Default.Equals(value3, other.value3),
            5 => EqualityComparer<T4>.Default.Equals(value4, other.value4),
            6 => EqualityComparer<T5>.Default.Equals(value5, other.value5),
            7 => EqualityComparer<T6>.Default.Equals(value6, other.value6),
            8 => EqualityComparer<T7>.Default.Equals(value7, other.value7),
            9 => EqualityComparer<T8>.Default.Equals(value8, other.value8),
            10 => EqualityComparer<T9>.Default.Equals(value9, other.value9),
            11 => EqualityComparer<T10>.Default.Equals(value10, other.value10),
            12 => EqualityComparer<T11>.Default.Equals(value11, other.value11),
            13 => EqualityComparer<T12>.Default.Equals(value12, other.value12),
            14 => EqualityComparer<T13>.Default.Equals(value13, other.value13),
            15 => EqualityComparer<T14>.Default.Equals(value14, other.value14),
            16 => EqualityComparer<T15>.Default.Equals(value15, other.value15),
            _ => false,
        };

    public override bool Equals(object? obj) =>
        obj is BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15> other && Equals(other);

    public override int GetHashCode() =>
        caseIndex switch
        {
            0 => 0,
            1 => HashCode.Combine(1, EqualityComparer<T0>.Default.GetHashCode(value0!)),
            2 => HashCode.Combine(2, EqualityComparer<T1>.Default.GetHashCode(value1!)),
            3 => HashCode.Combine(3, EqualityComparer<T2>.Default.GetHashCode(value2!)),
            4 => HashCode.Combine(4, EqualityComparer<T3>.Default.GetHashCode(value3!)),
            5 => HashCode.Combine(5, EqualityComparer<T4>.Default.GetHashCode(value4!)),
            6 => HashCode.Combine(6, EqualityComparer<T5>.Default.GetHashCode(value5!)),
            7 => HashCode.Combine(7, EqualityComparer<T6>.Default.GetHashCode(value6!)),
            8 => HashCode.Combine(8, EqualityComparer<T7>.Default.GetHashCode(value7!)),
            9 => HashCode.Combine(9, EqualityComparer<T8>.Default.GetHashCode(value8!)),
            10 => HashCode.Combine(10, EqualityComparer<T9>.Default.GetHashCode(value9!)),
            11 => HashCode.Combine(11, EqualityComparer<T10>.Default.GetHashCode(value10!)),
            12 => HashCode.Combine(12, EqualityComparer<T11>.Default.GetHashCode(value11!)),
            13 => HashCode.Combine(13, EqualityComparer<T12>.Default.GetHashCode(value12!)),
            14 => HashCode.Combine(14, EqualityComparer<T13>.Default.GetHashCode(value13!)),
            15 => HashCode.Combine(15, EqualityComparer<T14>.Default.GetHashCode(value14!)),
            16 => HashCode.Combine(16, EqualityComparer<T15>.Default.GetHashCode(value15!)),
            _ => 0,
        };

    public static bool operator ==(BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15> left, BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15> right) =>
        left.Equals(right);

    public static bool operator !=(BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15> left, BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15> right) =>
        !left.Equals(right);

    internal int ActiveCaseForCodec => caseIndex switch
    {
        1 => 0,
        2 => 1,
        3 => 2,
        4 => 3,
        5 => 4,
        6 => 5,
        7 => 6,
        8 => 7,
        9 => 8,
        10 => 9,
        11 => 10,
        12 => 11,
        13 => 12,
        14 => 13,
        15 => 14,
        16 => 15,
        _ => throw InvalidCaseForOperation(),
    };

    internal object? ValueForCodec => caseIndex switch
    {
        1 => value0,
        2 => value1,
        3 => value2,
        4 => value3,
        5 => value4,
        6 => value5,
        7 => value6,
        8 => value7,
        9 => value8,
        10 => value9,
        11 => value10,
        12 => value11,
        13 => value12,
        14 => value13,
        15 => value14,
        16 => value15,
        _ => throw InvalidCaseForOperation(),
    };

    private InvalidOperationException InvalidCase(int requested) =>
        new(
            caseIndex == 0
                ? "The BAML union is uninitialized."
                : $"The BAML union does not contain T{requested}.");

    private InvalidOperationException InvalidCaseForOperation() =>
        new("The BAML union is uninitialized.");
}

public readonly struct BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16> : IEquatable<BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16>>
{
    private readonly byte caseIndex;
    private readonly T0 value0;
    private readonly T1 value1;
    private readonly T2 value2;
    private readonly T3 value3;
    private readonly T4 value4;
    private readonly T5 value5;
    private readonly T6 value6;
    private readonly T7 value7;
    private readonly T8 value8;
    private readonly T9 value9;
    private readonly T10 value10;
    private readonly T11 value11;
    private readonly T12 value12;
    private readonly T13 value13;
    private readonly T14 value14;
    private readonly T15 value15;
    private readonly T16 value16;

    private BamlUnion(byte caseIndex, T0 value0, T1 value1, T2 value2, T3 value3, T4 value4, T5 value5, T6 value6, T7 value7, T8 value8, T9 value9, T10 value10, T11 value11, T12 value12, T13 value13, T14 value14, T15 value15, T16 value16)
    {
        this.caseIndex = caseIndex;
        this.value0 = value0;
        this.value1 = value1;
        this.value2 = value2;
        this.value3 = value3;
        this.value4 = value4;
        this.value5 = value5;
        this.value6 = value6;
        this.value7 = value7;
        this.value8 = value8;
        this.value9 = value9;
        this.value10 = value10;
        this.value11 = value11;
        this.value12 = value12;
        this.value13 = value13;
        this.value14 = value14;
        this.value15 = value15;
        this.value16 = value16;
    }

    public bool IsT0 => caseIndex == 1;

    public T0 AsT0 => caseIndex == 1
        ? value0
        : throw InvalidCase(0);

    public bool IsT1 => caseIndex == 2;

    public T1 AsT1 => caseIndex == 2
        ? value1
        : throw InvalidCase(1);

    public bool IsT2 => caseIndex == 3;

    public T2 AsT2 => caseIndex == 3
        ? value2
        : throw InvalidCase(2);

    public bool IsT3 => caseIndex == 4;

    public T3 AsT3 => caseIndex == 4
        ? value3
        : throw InvalidCase(3);

    public bool IsT4 => caseIndex == 5;

    public T4 AsT4 => caseIndex == 5
        ? value4
        : throw InvalidCase(4);

    public bool IsT5 => caseIndex == 6;

    public T5 AsT5 => caseIndex == 6
        ? value5
        : throw InvalidCase(5);

    public bool IsT6 => caseIndex == 7;

    public T6 AsT6 => caseIndex == 7
        ? value6
        : throw InvalidCase(6);

    public bool IsT7 => caseIndex == 8;

    public T7 AsT7 => caseIndex == 8
        ? value7
        : throw InvalidCase(7);

    public bool IsT8 => caseIndex == 9;

    public T8 AsT8 => caseIndex == 9
        ? value8
        : throw InvalidCase(8);

    public bool IsT9 => caseIndex == 10;

    public T9 AsT9 => caseIndex == 10
        ? value9
        : throw InvalidCase(9);

    public bool IsT10 => caseIndex == 11;

    public T10 AsT10 => caseIndex == 11
        ? value10
        : throw InvalidCase(10);

    public bool IsT11 => caseIndex == 12;

    public T11 AsT11 => caseIndex == 12
        ? value11
        : throw InvalidCase(11);

    public bool IsT12 => caseIndex == 13;

    public T12 AsT12 => caseIndex == 13
        ? value12
        : throw InvalidCase(12);

    public bool IsT13 => caseIndex == 14;

    public T13 AsT13 => caseIndex == 14
        ? value13
        : throw InvalidCase(13);

    public bool IsT14 => caseIndex == 15;

    public T14 AsT14 => caseIndex == 15
        ? value14
        : throw InvalidCase(14);

    public bool IsT15 => caseIndex == 16;

    public T15 AsT15 => caseIndex == 16
        ? value15
        : throw InvalidCase(15);

    public bool IsT16 => caseIndex == 17;

    public T16 AsT16 => caseIndex == 17
        ? value16
        : throw InvalidCase(16);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16> FromT0(T0 value) =>
        new(1, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16> FromT1(T1 value) =>
        new(2, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16> FromT2(T2 value) =>
        new(3, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16> FromT3(T3 value) =>
        new(4, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16> FromT4(T4 value) =>
        new(5, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16> FromT5(T5 value) =>
        new(6, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16> FromT6(T6 value) =>
        new(7, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16> FromT7(T7 value) =>
        new(8, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16> FromT8(T8 value) =>
        new(9, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16> FromT9(T9 value) =>
        new(10, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16> FromT10(T10 value) =>
        new(11, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16> FromT11(T11 value) =>
        new(12, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16> FromT12(T12 value) =>
        new(13, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16> FromT13(T13 value) =>
        new(14, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16> FromT14(T14 value) =>
        new(15, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16> FromT15(T15 value) =>
        new(16, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16> FromT16(T16 value) =>
        new(17, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value);

    public TResult Match<TResult>(
        Func<T0, TResult> onT0,
        Func<T1, TResult> onT1,
        Func<T2, TResult> onT2,
        Func<T3, TResult> onT3,
        Func<T4, TResult> onT4,
        Func<T5, TResult> onT5,
        Func<T6, TResult> onT6,
        Func<T7, TResult> onT7,
        Func<T8, TResult> onT8,
        Func<T9, TResult> onT9,
        Func<T10, TResult> onT10,
        Func<T11, TResult> onT11,
        Func<T12, TResult> onT12,
        Func<T13, TResult> onT13,
        Func<T14, TResult> onT14,
        Func<T15, TResult> onT15,
        Func<T16, TResult> onT16)
    {
        ArgumentNullException.ThrowIfNull(onT0);
        ArgumentNullException.ThrowIfNull(onT1);
        ArgumentNullException.ThrowIfNull(onT2);
        ArgumentNullException.ThrowIfNull(onT3);
        ArgumentNullException.ThrowIfNull(onT4);
        ArgumentNullException.ThrowIfNull(onT5);
        ArgumentNullException.ThrowIfNull(onT6);
        ArgumentNullException.ThrowIfNull(onT7);
        ArgumentNullException.ThrowIfNull(onT8);
        ArgumentNullException.ThrowIfNull(onT9);
        ArgumentNullException.ThrowIfNull(onT10);
        ArgumentNullException.ThrowIfNull(onT11);
        ArgumentNullException.ThrowIfNull(onT12);
        ArgumentNullException.ThrowIfNull(onT13);
        ArgumentNullException.ThrowIfNull(onT14);
        ArgumentNullException.ThrowIfNull(onT15);
        ArgumentNullException.ThrowIfNull(onT16);
        return caseIndex switch
        {
            1 => onT0(value0),
            2 => onT1(value1),
            3 => onT2(value2),
            4 => onT3(value3),
            5 => onT4(value4),
            6 => onT5(value5),
            7 => onT6(value6),
            8 => onT7(value7),
            9 => onT8(value8),
            10 => onT9(value9),
            11 => onT10(value10),
            12 => onT11(value11),
            13 => onT12(value12),
            14 => onT13(value13),
            15 => onT14(value14),
            16 => onT15(value15),
            17 => onT16(value16),
            _ => throw InvalidCaseForOperation(),
        };
    }

    public void Switch(
        Action<T0> onT0,
        Action<T1> onT1,
        Action<T2> onT2,
        Action<T3> onT3,
        Action<T4> onT4,
        Action<T5> onT5,
        Action<T6> onT6,
        Action<T7> onT7,
        Action<T8> onT8,
        Action<T9> onT9,
        Action<T10> onT10,
        Action<T11> onT11,
        Action<T12> onT12,
        Action<T13> onT13,
        Action<T14> onT14,
        Action<T15> onT15,
        Action<T16> onT16)
    {
        ArgumentNullException.ThrowIfNull(onT0);
        ArgumentNullException.ThrowIfNull(onT1);
        ArgumentNullException.ThrowIfNull(onT2);
        ArgumentNullException.ThrowIfNull(onT3);
        ArgumentNullException.ThrowIfNull(onT4);
        ArgumentNullException.ThrowIfNull(onT5);
        ArgumentNullException.ThrowIfNull(onT6);
        ArgumentNullException.ThrowIfNull(onT7);
        ArgumentNullException.ThrowIfNull(onT8);
        ArgumentNullException.ThrowIfNull(onT9);
        ArgumentNullException.ThrowIfNull(onT10);
        ArgumentNullException.ThrowIfNull(onT11);
        ArgumentNullException.ThrowIfNull(onT12);
        ArgumentNullException.ThrowIfNull(onT13);
        ArgumentNullException.ThrowIfNull(onT14);
        ArgumentNullException.ThrowIfNull(onT15);
        ArgumentNullException.ThrowIfNull(onT16);
        switch (caseIndex)
        {
            case 1:
                onT0(value0);
                return;
            case 2:
                onT1(value1);
                return;
            case 3:
                onT2(value2);
                return;
            case 4:
                onT3(value3);
                return;
            case 5:
                onT4(value4);
                return;
            case 6:
                onT5(value5);
                return;
            case 7:
                onT6(value6);
                return;
            case 8:
                onT7(value7);
                return;
            case 9:
                onT8(value8);
                return;
            case 10:
                onT9(value9);
                return;
            case 11:
                onT10(value10);
                return;
            case 12:
                onT11(value11);
                return;
            case 13:
                onT12(value12);
                return;
            case 14:
                onT13(value13);
                return;
            case 15:
                onT14(value14);
                return;
            case 16:
                onT15(value15);
                return;
            case 17:
                onT16(value16);
                return;
            default:
                throw InvalidCaseForOperation();
        }
    }

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16>(T0 value) =>
        FromT0(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16>(T1 value) =>
        FromT1(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16>(T2 value) =>
        FromT2(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16>(T3 value) =>
        FromT3(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16>(T4 value) =>
        FromT4(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16>(T5 value) =>
        FromT5(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16>(T6 value) =>
        FromT6(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16>(T7 value) =>
        FromT7(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16>(T8 value) =>
        FromT8(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16>(T9 value) =>
        FromT9(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16>(T10 value) =>
        FromT10(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16>(T11 value) =>
        FromT11(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16>(T12 value) =>
        FromT12(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16>(T13 value) =>
        FromT13(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16>(T14 value) =>
        FromT14(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16>(T15 value) =>
        FromT15(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16>(T16 value) =>
        FromT16(value);

    public bool Equals(BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16> other) =>
        caseIndex == other.caseIndex
        && caseIndex switch
        {
            0 => true,
            1 => EqualityComparer<T0>.Default.Equals(value0, other.value0),
            2 => EqualityComparer<T1>.Default.Equals(value1, other.value1),
            3 => EqualityComparer<T2>.Default.Equals(value2, other.value2),
            4 => EqualityComparer<T3>.Default.Equals(value3, other.value3),
            5 => EqualityComparer<T4>.Default.Equals(value4, other.value4),
            6 => EqualityComparer<T5>.Default.Equals(value5, other.value5),
            7 => EqualityComparer<T6>.Default.Equals(value6, other.value6),
            8 => EqualityComparer<T7>.Default.Equals(value7, other.value7),
            9 => EqualityComparer<T8>.Default.Equals(value8, other.value8),
            10 => EqualityComparer<T9>.Default.Equals(value9, other.value9),
            11 => EqualityComparer<T10>.Default.Equals(value10, other.value10),
            12 => EqualityComparer<T11>.Default.Equals(value11, other.value11),
            13 => EqualityComparer<T12>.Default.Equals(value12, other.value12),
            14 => EqualityComparer<T13>.Default.Equals(value13, other.value13),
            15 => EqualityComparer<T14>.Default.Equals(value14, other.value14),
            16 => EqualityComparer<T15>.Default.Equals(value15, other.value15),
            17 => EqualityComparer<T16>.Default.Equals(value16, other.value16),
            _ => false,
        };

    public override bool Equals(object? obj) =>
        obj is BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16> other && Equals(other);

    public override int GetHashCode() =>
        caseIndex switch
        {
            0 => 0,
            1 => HashCode.Combine(1, EqualityComparer<T0>.Default.GetHashCode(value0!)),
            2 => HashCode.Combine(2, EqualityComparer<T1>.Default.GetHashCode(value1!)),
            3 => HashCode.Combine(3, EqualityComparer<T2>.Default.GetHashCode(value2!)),
            4 => HashCode.Combine(4, EqualityComparer<T3>.Default.GetHashCode(value3!)),
            5 => HashCode.Combine(5, EqualityComparer<T4>.Default.GetHashCode(value4!)),
            6 => HashCode.Combine(6, EqualityComparer<T5>.Default.GetHashCode(value5!)),
            7 => HashCode.Combine(7, EqualityComparer<T6>.Default.GetHashCode(value6!)),
            8 => HashCode.Combine(8, EqualityComparer<T7>.Default.GetHashCode(value7!)),
            9 => HashCode.Combine(9, EqualityComparer<T8>.Default.GetHashCode(value8!)),
            10 => HashCode.Combine(10, EqualityComparer<T9>.Default.GetHashCode(value9!)),
            11 => HashCode.Combine(11, EqualityComparer<T10>.Default.GetHashCode(value10!)),
            12 => HashCode.Combine(12, EqualityComparer<T11>.Default.GetHashCode(value11!)),
            13 => HashCode.Combine(13, EqualityComparer<T12>.Default.GetHashCode(value12!)),
            14 => HashCode.Combine(14, EqualityComparer<T13>.Default.GetHashCode(value13!)),
            15 => HashCode.Combine(15, EqualityComparer<T14>.Default.GetHashCode(value14!)),
            16 => HashCode.Combine(16, EqualityComparer<T15>.Default.GetHashCode(value15!)),
            17 => HashCode.Combine(17, EqualityComparer<T16>.Default.GetHashCode(value16!)),
            _ => 0,
        };

    public static bool operator ==(BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16> left, BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16> right) =>
        left.Equals(right);

    public static bool operator !=(BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16> left, BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16> right) =>
        !left.Equals(right);

    internal int ActiveCaseForCodec => caseIndex switch
    {
        1 => 0,
        2 => 1,
        3 => 2,
        4 => 3,
        5 => 4,
        6 => 5,
        7 => 6,
        8 => 7,
        9 => 8,
        10 => 9,
        11 => 10,
        12 => 11,
        13 => 12,
        14 => 13,
        15 => 14,
        16 => 15,
        17 => 16,
        _ => throw InvalidCaseForOperation(),
    };

    internal object? ValueForCodec => caseIndex switch
    {
        1 => value0,
        2 => value1,
        3 => value2,
        4 => value3,
        5 => value4,
        6 => value5,
        7 => value6,
        8 => value7,
        9 => value8,
        10 => value9,
        11 => value10,
        12 => value11,
        13 => value12,
        14 => value13,
        15 => value14,
        16 => value15,
        17 => value16,
        _ => throw InvalidCaseForOperation(),
    };

    private InvalidOperationException InvalidCase(int requested) =>
        new(
            caseIndex == 0
                ? "The BAML union is uninitialized."
                : $"The BAML union does not contain T{requested}.");

    private InvalidOperationException InvalidCaseForOperation() =>
        new("The BAML union is uninitialized.");
}

public readonly struct BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17> : IEquatable<BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17>>
{
    private readonly byte caseIndex;
    private readonly T0 value0;
    private readonly T1 value1;
    private readonly T2 value2;
    private readonly T3 value3;
    private readonly T4 value4;
    private readonly T5 value5;
    private readonly T6 value6;
    private readonly T7 value7;
    private readonly T8 value8;
    private readonly T9 value9;
    private readonly T10 value10;
    private readonly T11 value11;
    private readonly T12 value12;
    private readonly T13 value13;
    private readonly T14 value14;
    private readonly T15 value15;
    private readonly T16 value16;
    private readonly T17 value17;

    private BamlUnion(byte caseIndex, T0 value0, T1 value1, T2 value2, T3 value3, T4 value4, T5 value5, T6 value6, T7 value7, T8 value8, T9 value9, T10 value10, T11 value11, T12 value12, T13 value13, T14 value14, T15 value15, T16 value16, T17 value17)
    {
        this.caseIndex = caseIndex;
        this.value0 = value0;
        this.value1 = value1;
        this.value2 = value2;
        this.value3 = value3;
        this.value4 = value4;
        this.value5 = value5;
        this.value6 = value6;
        this.value7 = value7;
        this.value8 = value8;
        this.value9 = value9;
        this.value10 = value10;
        this.value11 = value11;
        this.value12 = value12;
        this.value13 = value13;
        this.value14 = value14;
        this.value15 = value15;
        this.value16 = value16;
        this.value17 = value17;
    }

    public bool IsT0 => caseIndex == 1;

    public T0 AsT0 => caseIndex == 1
        ? value0
        : throw InvalidCase(0);

    public bool IsT1 => caseIndex == 2;

    public T1 AsT1 => caseIndex == 2
        ? value1
        : throw InvalidCase(1);

    public bool IsT2 => caseIndex == 3;

    public T2 AsT2 => caseIndex == 3
        ? value2
        : throw InvalidCase(2);

    public bool IsT3 => caseIndex == 4;

    public T3 AsT3 => caseIndex == 4
        ? value3
        : throw InvalidCase(3);

    public bool IsT4 => caseIndex == 5;

    public T4 AsT4 => caseIndex == 5
        ? value4
        : throw InvalidCase(4);

    public bool IsT5 => caseIndex == 6;

    public T5 AsT5 => caseIndex == 6
        ? value5
        : throw InvalidCase(5);

    public bool IsT6 => caseIndex == 7;

    public T6 AsT6 => caseIndex == 7
        ? value6
        : throw InvalidCase(6);

    public bool IsT7 => caseIndex == 8;

    public T7 AsT7 => caseIndex == 8
        ? value7
        : throw InvalidCase(7);

    public bool IsT8 => caseIndex == 9;

    public T8 AsT8 => caseIndex == 9
        ? value8
        : throw InvalidCase(8);

    public bool IsT9 => caseIndex == 10;

    public T9 AsT9 => caseIndex == 10
        ? value9
        : throw InvalidCase(9);

    public bool IsT10 => caseIndex == 11;

    public T10 AsT10 => caseIndex == 11
        ? value10
        : throw InvalidCase(10);

    public bool IsT11 => caseIndex == 12;

    public T11 AsT11 => caseIndex == 12
        ? value11
        : throw InvalidCase(11);

    public bool IsT12 => caseIndex == 13;

    public T12 AsT12 => caseIndex == 13
        ? value12
        : throw InvalidCase(12);

    public bool IsT13 => caseIndex == 14;

    public T13 AsT13 => caseIndex == 14
        ? value13
        : throw InvalidCase(13);

    public bool IsT14 => caseIndex == 15;

    public T14 AsT14 => caseIndex == 15
        ? value14
        : throw InvalidCase(14);

    public bool IsT15 => caseIndex == 16;

    public T15 AsT15 => caseIndex == 16
        ? value15
        : throw InvalidCase(15);

    public bool IsT16 => caseIndex == 17;

    public T16 AsT16 => caseIndex == 17
        ? value16
        : throw InvalidCase(16);

    public bool IsT17 => caseIndex == 18;

    public T17 AsT17 => caseIndex == 18
        ? value17
        : throw InvalidCase(17);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17> FromT0(T0 value) =>
        new(1, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17> FromT1(T1 value) =>
        new(2, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17> FromT2(T2 value) =>
        new(3, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17> FromT3(T3 value) =>
        new(4, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17> FromT4(T4 value) =>
        new(5, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17> FromT5(T5 value) =>
        new(6, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17> FromT6(T6 value) =>
        new(7, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17> FromT7(T7 value) =>
        new(8, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17> FromT8(T8 value) =>
        new(9, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17> FromT9(T9 value) =>
        new(10, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17> FromT10(T10 value) =>
        new(11, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17> FromT11(T11 value) =>
        new(12, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17> FromT12(T12 value) =>
        new(13, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17> FromT13(T13 value) =>
        new(14, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17> FromT14(T14 value) =>
        new(15, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17> FromT15(T15 value) =>
        new(16, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17> FromT16(T16 value) =>
        new(17, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17> FromT17(T17 value) =>
        new(18, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value);

    public TResult Match<TResult>(
        Func<T0, TResult> onT0,
        Func<T1, TResult> onT1,
        Func<T2, TResult> onT2,
        Func<T3, TResult> onT3,
        Func<T4, TResult> onT4,
        Func<T5, TResult> onT5,
        Func<T6, TResult> onT6,
        Func<T7, TResult> onT7,
        Func<T8, TResult> onT8,
        Func<T9, TResult> onT9,
        Func<T10, TResult> onT10,
        Func<T11, TResult> onT11,
        Func<T12, TResult> onT12,
        Func<T13, TResult> onT13,
        Func<T14, TResult> onT14,
        Func<T15, TResult> onT15,
        Func<T16, TResult> onT16,
        Func<T17, TResult> onT17)
    {
        ArgumentNullException.ThrowIfNull(onT0);
        ArgumentNullException.ThrowIfNull(onT1);
        ArgumentNullException.ThrowIfNull(onT2);
        ArgumentNullException.ThrowIfNull(onT3);
        ArgumentNullException.ThrowIfNull(onT4);
        ArgumentNullException.ThrowIfNull(onT5);
        ArgumentNullException.ThrowIfNull(onT6);
        ArgumentNullException.ThrowIfNull(onT7);
        ArgumentNullException.ThrowIfNull(onT8);
        ArgumentNullException.ThrowIfNull(onT9);
        ArgumentNullException.ThrowIfNull(onT10);
        ArgumentNullException.ThrowIfNull(onT11);
        ArgumentNullException.ThrowIfNull(onT12);
        ArgumentNullException.ThrowIfNull(onT13);
        ArgumentNullException.ThrowIfNull(onT14);
        ArgumentNullException.ThrowIfNull(onT15);
        ArgumentNullException.ThrowIfNull(onT16);
        ArgumentNullException.ThrowIfNull(onT17);
        return caseIndex switch
        {
            1 => onT0(value0),
            2 => onT1(value1),
            3 => onT2(value2),
            4 => onT3(value3),
            5 => onT4(value4),
            6 => onT5(value5),
            7 => onT6(value6),
            8 => onT7(value7),
            9 => onT8(value8),
            10 => onT9(value9),
            11 => onT10(value10),
            12 => onT11(value11),
            13 => onT12(value12),
            14 => onT13(value13),
            15 => onT14(value14),
            16 => onT15(value15),
            17 => onT16(value16),
            18 => onT17(value17),
            _ => throw InvalidCaseForOperation(),
        };
    }

    public void Switch(
        Action<T0> onT0,
        Action<T1> onT1,
        Action<T2> onT2,
        Action<T3> onT3,
        Action<T4> onT4,
        Action<T5> onT5,
        Action<T6> onT6,
        Action<T7> onT7,
        Action<T8> onT8,
        Action<T9> onT9,
        Action<T10> onT10,
        Action<T11> onT11,
        Action<T12> onT12,
        Action<T13> onT13,
        Action<T14> onT14,
        Action<T15> onT15,
        Action<T16> onT16,
        Action<T17> onT17)
    {
        ArgumentNullException.ThrowIfNull(onT0);
        ArgumentNullException.ThrowIfNull(onT1);
        ArgumentNullException.ThrowIfNull(onT2);
        ArgumentNullException.ThrowIfNull(onT3);
        ArgumentNullException.ThrowIfNull(onT4);
        ArgumentNullException.ThrowIfNull(onT5);
        ArgumentNullException.ThrowIfNull(onT6);
        ArgumentNullException.ThrowIfNull(onT7);
        ArgumentNullException.ThrowIfNull(onT8);
        ArgumentNullException.ThrowIfNull(onT9);
        ArgumentNullException.ThrowIfNull(onT10);
        ArgumentNullException.ThrowIfNull(onT11);
        ArgumentNullException.ThrowIfNull(onT12);
        ArgumentNullException.ThrowIfNull(onT13);
        ArgumentNullException.ThrowIfNull(onT14);
        ArgumentNullException.ThrowIfNull(onT15);
        ArgumentNullException.ThrowIfNull(onT16);
        ArgumentNullException.ThrowIfNull(onT17);
        switch (caseIndex)
        {
            case 1:
                onT0(value0);
                return;
            case 2:
                onT1(value1);
                return;
            case 3:
                onT2(value2);
                return;
            case 4:
                onT3(value3);
                return;
            case 5:
                onT4(value4);
                return;
            case 6:
                onT5(value5);
                return;
            case 7:
                onT6(value6);
                return;
            case 8:
                onT7(value7);
                return;
            case 9:
                onT8(value8);
                return;
            case 10:
                onT9(value9);
                return;
            case 11:
                onT10(value10);
                return;
            case 12:
                onT11(value11);
                return;
            case 13:
                onT12(value12);
                return;
            case 14:
                onT13(value13);
                return;
            case 15:
                onT14(value14);
                return;
            case 16:
                onT15(value15);
                return;
            case 17:
                onT16(value16);
                return;
            case 18:
                onT17(value17);
                return;
            default:
                throw InvalidCaseForOperation();
        }
    }

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17>(T0 value) =>
        FromT0(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17>(T1 value) =>
        FromT1(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17>(T2 value) =>
        FromT2(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17>(T3 value) =>
        FromT3(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17>(T4 value) =>
        FromT4(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17>(T5 value) =>
        FromT5(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17>(T6 value) =>
        FromT6(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17>(T7 value) =>
        FromT7(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17>(T8 value) =>
        FromT8(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17>(T9 value) =>
        FromT9(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17>(T10 value) =>
        FromT10(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17>(T11 value) =>
        FromT11(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17>(T12 value) =>
        FromT12(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17>(T13 value) =>
        FromT13(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17>(T14 value) =>
        FromT14(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17>(T15 value) =>
        FromT15(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17>(T16 value) =>
        FromT16(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17>(T17 value) =>
        FromT17(value);

    public bool Equals(BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17> other) =>
        caseIndex == other.caseIndex
        && caseIndex switch
        {
            0 => true,
            1 => EqualityComparer<T0>.Default.Equals(value0, other.value0),
            2 => EqualityComparer<T1>.Default.Equals(value1, other.value1),
            3 => EqualityComparer<T2>.Default.Equals(value2, other.value2),
            4 => EqualityComparer<T3>.Default.Equals(value3, other.value3),
            5 => EqualityComparer<T4>.Default.Equals(value4, other.value4),
            6 => EqualityComparer<T5>.Default.Equals(value5, other.value5),
            7 => EqualityComparer<T6>.Default.Equals(value6, other.value6),
            8 => EqualityComparer<T7>.Default.Equals(value7, other.value7),
            9 => EqualityComparer<T8>.Default.Equals(value8, other.value8),
            10 => EqualityComparer<T9>.Default.Equals(value9, other.value9),
            11 => EqualityComparer<T10>.Default.Equals(value10, other.value10),
            12 => EqualityComparer<T11>.Default.Equals(value11, other.value11),
            13 => EqualityComparer<T12>.Default.Equals(value12, other.value12),
            14 => EqualityComparer<T13>.Default.Equals(value13, other.value13),
            15 => EqualityComparer<T14>.Default.Equals(value14, other.value14),
            16 => EqualityComparer<T15>.Default.Equals(value15, other.value15),
            17 => EqualityComparer<T16>.Default.Equals(value16, other.value16),
            18 => EqualityComparer<T17>.Default.Equals(value17, other.value17),
            _ => false,
        };

    public override bool Equals(object? obj) =>
        obj is BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17> other && Equals(other);

    public override int GetHashCode() =>
        caseIndex switch
        {
            0 => 0,
            1 => HashCode.Combine(1, EqualityComparer<T0>.Default.GetHashCode(value0!)),
            2 => HashCode.Combine(2, EqualityComparer<T1>.Default.GetHashCode(value1!)),
            3 => HashCode.Combine(3, EqualityComparer<T2>.Default.GetHashCode(value2!)),
            4 => HashCode.Combine(4, EqualityComparer<T3>.Default.GetHashCode(value3!)),
            5 => HashCode.Combine(5, EqualityComparer<T4>.Default.GetHashCode(value4!)),
            6 => HashCode.Combine(6, EqualityComparer<T5>.Default.GetHashCode(value5!)),
            7 => HashCode.Combine(7, EqualityComparer<T6>.Default.GetHashCode(value6!)),
            8 => HashCode.Combine(8, EqualityComparer<T7>.Default.GetHashCode(value7!)),
            9 => HashCode.Combine(9, EqualityComparer<T8>.Default.GetHashCode(value8!)),
            10 => HashCode.Combine(10, EqualityComparer<T9>.Default.GetHashCode(value9!)),
            11 => HashCode.Combine(11, EqualityComparer<T10>.Default.GetHashCode(value10!)),
            12 => HashCode.Combine(12, EqualityComparer<T11>.Default.GetHashCode(value11!)),
            13 => HashCode.Combine(13, EqualityComparer<T12>.Default.GetHashCode(value12!)),
            14 => HashCode.Combine(14, EqualityComparer<T13>.Default.GetHashCode(value13!)),
            15 => HashCode.Combine(15, EqualityComparer<T14>.Default.GetHashCode(value14!)),
            16 => HashCode.Combine(16, EqualityComparer<T15>.Default.GetHashCode(value15!)),
            17 => HashCode.Combine(17, EqualityComparer<T16>.Default.GetHashCode(value16!)),
            18 => HashCode.Combine(18, EqualityComparer<T17>.Default.GetHashCode(value17!)),
            _ => 0,
        };

    public static bool operator ==(BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17> left, BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17> right) =>
        left.Equals(right);

    public static bool operator !=(BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17> left, BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17> right) =>
        !left.Equals(right);

    internal int ActiveCaseForCodec => caseIndex switch
    {
        1 => 0,
        2 => 1,
        3 => 2,
        4 => 3,
        5 => 4,
        6 => 5,
        7 => 6,
        8 => 7,
        9 => 8,
        10 => 9,
        11 => 10,
        12 => 11,
        13 => 12,
        14 => 13,
        15 => 14,
        16 => 15,
        17 => 16,
        18 => 17,
        _ => throw InvalidCaseForOperation(),
    };

    internal object? ValueForCodec => caseIndex switch
    {
        1 => value0,
        2 => value1,
        3 => value2,
        4 => value3,
        5 => value4,
        6 => value5,
        7 => value6,
        8 => value7,
        9 => value8,
        10 => value9,
        11 => value10,
        12 => value11,
        13 => value12,
        14 => value13,
        15 => value14,
        16 => value15,
        17 => value16,
        18 => value17,
        _ => throw InvalidCaseForOperation(),
    };

    private InvalidOperationException InvalidCase(int requested) =>
        new(
            caseIndex == 0
                ? "The BAML union is uninitialized."
                : $"The BAML union does not contain T{requested}.");

    private InvalidOperationException InvalidCaseForOperation() =>
        new("The BAML union is uninitialized.");
}

public readonly struct BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18> : IEquatable<BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18>>
{
    private readonly byte caseIndex;
    private readonly T0 value0;
    private readonly T1 value1;
    private readonly T2 value2;
    private readonly T3 value3;
    private readonly T4 value4;
    private readonly T5 value5;
    private readonly T6 value6;
    private readonly T7 value7;
    private readonly T8 value8;
    private readonly T9 value9;
    private readonly T10 value10;
    private readonly T11 value11;
    private readonly T12 value12;
    private readonly T13 value13;
    private readonly T14 value14;
    private readonly T15 value15;
    private readonly T16 value16;
    private readonly T17 value17;
    private readonly T18 value18;

    private BamlUnion(byte caseIndex, T0 value0, T1 value1, T2 value2, T3 value3, T4 value4, T5 value5, T6 value6, T7 value7, T8 value8, T9 value9, T10 value10, T11 value11, T12 value12, T13 value13, T14 value14, T15 value15, T16 value16, T17 value17, T18 value18)
    {
        this.caseIndex = caseIndex;
        this.value0 = value0;
        this.value1 = value1;
        this.value2 = value2;
        this.value3 = value3;
        this.value4 = value4;
        this.value5 = value5;
        this.value6 = value6;
        this.value7 = value7;
        this.value8 = value8;
        this.value9 = value9;
        this.value10 = value10;
        this.value11 = value11;
        this.value12 = value12;
        this.value13 = value13;
        this.value14 = value14;
        this.value15 = value15;
        this.value16 = value16;
        this.value17 = value17;
        this.value18 = value18;
    }

    public bool IsT0 => caseIndex == 1;

    public T0 AsT0 => caseIndex == 1
        ? value0
        : throw InvalidCase(0);

    public bool IsT1 => caseIndex == 2;

    public T1 AsT1 => caseIndex == 2
        ? value1
        : throw InvalidCase(1);

    public bool IsT2 => caseIndex == 3;

    public T2 AsT2 => caseIndex == 3
        ? value2
        : throw InvalidCase(2);

    public bool IsT3 => caseIndex == 4;

    public T3 AsT3 => caseIndex == 4
        ? value3
        : throw InvalidCase(3);

    public bool IsT4 => caseIndex == 5;

    public T4 AsT4 => caseIndex == 5
        ? value4
        : throw InvalidCase(4);

    public bool IsT5 => caseIndex == 6;

    public T5 AsT5 => caseIndex == 6
        ? value5
        : throw InvalidCase(5);

    public bool IsT6 => caseIndex == 7;

    public T6 AsT6 => caseIndex == 7
        ? value6
        : throw InvalidCase(6);

    public bool IsT7 => caseIndex == 8;

    public T7 AsT7 => caseIndex == 8
        ? value7
        : throw InvalidCase(7);

    public bool IsT8 => caseIndex == 9;

    public T8 AsT8 => caseIndex == 9
        ? value8
        : throw InvalidCase(8);

    public bool IsT9 => caseIndex == 10;

    public T9 AsT9 => caseIndex == 10
        ? value9
        : throw InvalidCase(9);

    public bool IsT10 => caseIndex == 11;

    public T10 AsT10 => caseIndex == 11
        ? value10
        : throw InvalidCase(10);

    public bool IsT11 => caseIndex == 12;

    public T11 AsT11 => caseIndex == 12
        ? value11
        : throw InvalidCase(11);

    public bool IsT12 => caseIndex == 13;

    public T12 AsT12 => caseIndex == 13
        ? value12
        : throw InvalidCase(12);

    public bool IsT13 => caseIndex == 14;

    public T13 AsT13 => caseIndex == 14
        ? value13
        : throw InvalidCase(13);

    public bool IsT14 => caseIndex == 15;

    public T14 AsT14 => caseIndex == 15
        ? value14
        : throw InvalidCase(14);

    public bool IsT15 => caseIndex == 16;

    public T15 AsT15 => caseIndex == 16
        ? value15
        : throw InvalidCase(15);

    public bool IsT16 => caseIndex == 17;

    public T16 AsT16 => caseIndex == 17
        ? value16
        : throw InvalidCase(16);

    public bool IsT17 => caseIndex == 18;

    public T17 AsT17 => caseIndex == 18
        ? value17
        : throw InvalidCase(17);

    public bool IsT18 => caseIndex == 19;

    public T18 AsT18 => caseIndex == 19
        ? value18
        : throw InvalidCase(18);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18> FromT0(T0 value) =>
        new(1, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18> FromT1(T1 value) =>
        new(2, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18> FromT2(T2 value) =>
        new(3, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18> FromT3(T3 value) =>
        new(4, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18> FromT4(T4 value) =>
        new(5, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18> FromT5(T5 value) =>
        new(6, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18> FromT6(T6 value) =>
        new(7, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18> FromT7(T7 value) =>
        new(8, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18> FromT8(T8 value) =>
        new(9, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18> FromT9(T9 value) =>
        new(10, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18> FromT10(T10 value) =>
        new(11, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18> FromT11(T11 value) =>
        new(12, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18> FromT12(T12 value) =>
        new(13, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18> FromT13(T13 value) =>
        new(14, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18> FromT14(T14 value) =>
        new(15, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18> FromT15(T15 value) =>
        new(16, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18> FromT16(T16 value) =>
        new(17, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18> FromT17(T17 value) =>
        new(18, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18> FromT18(T18 value) =>
        new(19, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value);

    public TResult Match<TResult>(
        Func<T0, TResult> onT0,
        Func<T1, TResult> onT1,
        Func<T2, TResult> onT2,
        Func<T3, TResult> onT3,
        Func<T4, TResult> onT4,
        Func<T5, TResult> onT5,
        Func<T6, TResult> onT6,
        Func<T7, TResult> onT7,
        Func<T8, TResult> onT8,
        Func<T9, TResult> onT9,
        Func<T10, TResult> onT10,
        Func<T11, TResult> onT11,
        Func<T12, TResult> onT12,
        Func<T13, TResult> onT13,
        Func<T14, TResult> onT14,
        Func<T15, TResult> onT15,
        Func<T16, TResult> onT16,
        Func<T17, TResult> onT17,
        Func<T18, TResult> onT18)
    {
        ArgumentNullException.ThrowIfNull(onT0);
        ArgumentNullException.ThrowIfNull(onT1);
        ArgumentNullException.ThrowIfNull(onT2);
        ArgumentNullException.ThrowIfNull(onT3);
        ArgumentNullException.ThrowIfNull(onT4);
        ArgumentNullException.ThrowIfNull(onT5);
        ArgumentNullException.ThrowIfNull(onT6);
        ArgumentNullException.ThrowIfNull(onT7);
        ArgumentNullException.ThrowIfNull(onT8);
        ArgumentNullException.ThrowIfNull(onT9);
        ArgumentNullException.ThrowIfNull(onT10);
        ArgumentNullException.ThrowIfNull(onT11);
        ArgumentNullException.ThrowIfNull(onT12);
        ArgumentNullException.ThrowIfNull(onT13);
        ArgumentNullException.ThrowIfNull(onT14);
        ArgumentNullException.ThrowIfNull(onT15);
        ArgumentNullException.ThrowIfNull(onT16);
        ArgumentNullException.ThrowIfNull(onT17);
        ArgumentNullException.ThrowIfNull(onT18);
        return caseIndex switch
        {
            1 => onT0(value0),
            2 => onT1(value1),
            3 => onT2(value2),
            4 => onT3(value3),
            5 => onT4(value4),
            6 => onT5(value5),
            7 => onT6(value6),
            8 => onT7(value7),
            9 => onT8(value8),
            10 => onT9(value9),
            11 => onT10(value10),
            12 => onT11(value11),
            13 => onT12(value12),
            14 => onT13(value13),
            15 => onT14(value14),
            16 => onT15(value15),
            17 => onT16(value16),
            18 => onT17(value17),
            19 => onT18(value18),
            _ => throw InvalidCaseForOperation(),
        };
    }

    public void Switch(
        Action<T0> onT0,
        Action<T1> onT1,
        Action<T2> onT2,
        Action<T3> onT3,
        Action<T4> onT4,
        Action<T5> onT5,
        Action<T6> onT6,
        Action<T7> onT7,
        Action<T8> onT8,
        Action<T9> onT9,
        Action<T10> onT10,
        Action<T11> onT11,
        Action<T12> onT12,
        Action<T13> onT13,
        Action<T14> onT14,
        Action<T15> onT15,
        Action<T16> onT16,
        Action<T17> onT17,
        Action<T18> onT18)
    {
        ArgumentNullException.ThrowIfNull(onT0);
        ArgumentNullException.ThrowIfNull(onT1);
        ArgumentNullException.ThrowIfNull(onT2);
        ArgumentNullException.ThrowIfNull(onT3);
        ArgumentNullException.ThrowIfNull(onT4);
        ArgumentNullException.ThrowIfNull(onT5);
        ArgumentNullException.ThrowIfNull(onT6);
        ArgumentNullException.ThrowIfNull(onT7);
        ArgumentNullException.ThrowIfNull(onT8);
        ArgumentNullException.ThrowIfNull(onT9);
        ArgumentNullException.ThrowIfNull(onT10);
        ArgumentNullException.ThrowIfNull(onT11);
        ArgumentNullException.ThrowIfNull(onT12);
        ArgumentNullException.ThrowIfNull(onT13);
        ArgumentNullException.ThrowIfNull(onT14);
        ArgumentNullException.ThrowIfNull(onT15);
        ArgumentNullException.ThrowIfNull(onT16);
        ArgumentNullException.ThrowIfNull(onT17);
        ArgumentNullException.ThrowIfNull(onT18);
        switch (caseIndex)
        {
            case 1:
                onT0(value0);
                return;
            case 2:
                onT1(value1);
                return;
            case 3:
                onT2(value2);
                return;
            case 4:
                onT3(value3);
                return;
            case 5:
                onT4(value4);
                return;
            case 6:
                onT5(value5);
                return;
            case 7:
                onT6(value6);
                return;
            case 8:
                onT7(value7);
                return;
            case 9:
                onT8(value8);
                return;
            case 10:
                onT9(value9);
                return;
            case 11:
                onT10(value10);
                return;
            case 12:
                onT11(value11);
                return;
            case 13:
                onT12(value12);
                return;
            case 14:
                onT13(value13);
                return;
            case 15:
                onT14(value14);
                return;
            case 16:
                onT15(value15);
                return;
            case 17:
                onT16(value16);
                return;
            case 18:
                onT17(value17);
                return;
            case 19:
                onT18(value18);
                return;
            default:
                throw InvalidCaseForOperation();
        }
    }

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18>(T0 value) =>
        FromT0(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18>(T1 value) =>
        FromT1(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18>(T2 value) =>
        FromT2(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18>(T3 value) =>
        FromT3(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18>(T4 value) =>
        FromT4(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18>(T5 value) =>
        FromT5(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18>(T6 value) =>
        FromT6(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18>(T7 value) =>
        FromT7(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18>(T8 value) =>
        FromT8(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18>(T9 value) =>
        FromT9(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18>(T10 value) =>
        FromT10(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18>(T11 value) =>
        FromT11(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18>(T12 value) =>
        FromT12(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18>(T13 value) =>
        FromT13(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18>(T14 value) =>
        FromT14(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18>(T15 value) =>
        FromT15(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18>(T16 value) =>
        FromT16(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18>(T17 value) =>
        FromT17(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18>(T18 value) =>
        FromT18(value);

    public bool Equals(BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18> other) =>
        caseIndex == other.caseIndex
        && caseIndex switch
        {
            0 => true,
            1 => EqualityComparer<T0>.Default.Equals(value0, other.value0),
            2 => EqualityComparer<T1>.Default.Equals(value1, other.value1),
            3 => EqualityComparer<T2>.Default.Equals(value2, other.value2),
            4 => EqualityComparer<T3>.Default.Equals(value3, other.value3),
            5 => EqualityComparer<T4>.Default.Equals(value4, other.value4),
            6 => EqualityComparer<T5>.Default.Equals(value5, other.value5),
            7 => EqualityComparer<T6>.Default.Equals(value6, other.value6),
            8 => EqualityComparer<T7>.Default.Equals(value7, other.value7),
            9 => EqualityComparer<T8>.Default.Equals(value8, other.value8),
            10 => EqualityComparer<T9>.Default.Equals(value9, other.value9),
            11 => EqualityComparer<T10>.Default.Equals(value10, other.value10),
            12 => EqualityComparer<T11>.Default.Equals(value11, other.value11),
            13 => EqualityComparer<T12>.Default.Equals(value12, other.value12),
            14 => EqualityComparer<T13>.Default.Equals(value13, other.value13),
            15 => EqualityComparer<T14>.Default.Equals(value14, other.value14),
            16 => EqualityComparer<T15>.Default.Equals(value15, other.value15),
            17 => EqualityComparer<T16>.Default.Equals(value16, other.value16),
            18 => EqualityComparer<T17>.Default.Equals(value17, other.value17),
            19 => EqualityComparer<T18>.Default.Equals(value18, other.value18),
            _ => false,
        };

    public override bool Equals(object? obj) =>
        obj is BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18> other && Equals(other);

    public override int GetHashCode() =>
        caseIndex switch
        {
            0 => 0,
            1 => HashCode.Combine(1, EqualityComparer<T0>.Default.GetHashCode(value0!)),
            2 => HashCode.Combine(2, EqualityComparer<T1>.Default.GetHashCode(value1!)),
            3 => HashCode.Combine(3, EqualityComparer<T2>.Default.GetHashCode(value2!)),
            4 => HashCode.Combine(4, EqualityComparer<T3>.Default.GetHashCode(value3!)),
            5 => HashCode.Combine(5, EqualityComparer<T4>.Default.GetHashCode(value4!)),
            6 => HashCode.Combine(6, EqualityComparer<T5>.Default.GetHashCode(value5!)),
            7 => HashCode.Combine(7, EqualityComparer<T6>.Default.GetHashCode(value6!)),
            8 => HashCode.Combine(8, EqualityComparer<T7>.Default.GetHashCode(value7!)),
            9 => HashCode.Combine(9, EqualityComparer<T8>.Default.GetHashCode(value8!)),
            10 => HashCode.Combine(10, EqualityComparer<T9>.Default.GetHashCode(value9!)),
            11 => HashCode.Combine(11, EqualityComparer<T10>.Default.GetHashCode(value10!)),
            12 => HashCode.Combine(12, EqualityComparer<T11>.Default.GetHashCode(value11!)),
            13 => HashCode.Combine(13, EqualityComparer<T12>.Default.GetHashCode(value12!)),
            14 => HashCode.Combine(14, EqualityComparer<T13>.Default.GetHashCode(value13!)),
            15 => HashCode.Combine(15, EqualityComparer<T14>.Default.GetHashCode(value14!)),
            16 => HashCode.Combine(16, EqualityComparer<T15>.Default.GetHashCode(value15!)),
            17 => HashCode.Combine(17, EqualityComparer<T16>.Default.GetHashCode(value16!)),
            18 => HashCode.Combine(18, EqualityComparer<T17>.Default.GetHashCode(value17!)),
            19 => HashCode.Combine(19, EqualityComparer<T18>.Default.GetHashCode(value18!)),
            _ => 0,
        };

    public static bool operator ==(BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18> left, BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18> right) =>
        left.Equals(right);

    public static bool operator !=(BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18> left, BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18> right) =>
        !left.Equals(right);

    internal int ActiveCaseForCodec => caseIndex switch
    {
        1 => 0,
        2 => 1,
        3 => 2,
        4 => 3,
        5 => 4,
        6 => 5,
        7 => 6,
        8 => 7,
        9 => 8,
        10 => 9,
        11 => 10,
        12 => 11,
        13 => 12,
        14 => 13,
        15 => 14,
        16 => 15,
        17 => 16,
        18 => 17,
        19 => 18,
        _ => throw InvalidCaseForOperation(),
    };

    internal object? ValueForCodec => caseIndex switch
    {
        1 => value0,
        2 => value1,
        3 => value2,
        4 => value3,
        5 => value4,
        6 => value5,
        7 => value6,
        8 => value7,
        9 => value8,
        10 => value9,
        11 => value10,
        12 => value11,
        13 => value12,
        14 => value13,
        15 => value14,
        16 => value15,
        17 => value16,
        18 => value17,
        19 => value18,
        _ => throw InvalidCaseForOperation(),
    };

    private InvalidOperationException InvalidCase(int requested) =>
        new(
            caseIndex == 0
                ? "The BAML union is uninitialized."
                : $"The BAML union does not contain T{requested}.");

    private InvalidOperationException InvalidCaseForOperation() =>
        new("The BAML union is uninitialized.");
}

public readonly struct BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19> : IEquatable<BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19>>
{
    private readonly byte caseIndex;
    private readonly T0 value0;
    private readonly T1 value1;
    private readonly T2 value2;
    private readonly T3 value3;
    private readonly T4 value4;
    private readonly T5 value5;
    private readonly T6 value6;
    private readonly T7 value7;
    private readonly T8 value8;
    private readonly T9 value9;
    private readonly T10 value10;
    private readonly T11 value11;
    private readonly T12 value12;
    private readonly T13 value13;
    private readonly T14 value14;
    private readonly T15 value15;
    private readonly T16 value16;
    private readonly T17 value17;
    private readonly T18 value18;
    private readonly T19 value19;

    private BamlUnion(byte caseIndex, T0 value0, T1 value1, T2 value2, T3 value3, T4 value4, T5 value5, T6 value6, T7 value7, T8 value8, T9 value9, T10 value10, T11 value11, T12 value12, T13 value13, T14 value14, T15 value15, T16 value16, T17 value17, T18 value18, T19 value19)
    {
        this.caseIndex = caseIndex;
        this.value0 = value0;
        this.value1 = value1;
        this.value2 = value2;
        this.value3 = value3;
        this.value4 = value4;
        this.value5 = value5;
        this.value6 = value6;
        this.value7 = value7;
        this.value8 = value8;
        this.value9 = value9;
        this.value10 = value10;
        this.value11 = value11;
        this.value12 = value12;
        this.value13 = value13;
        this.value14 = value14;
        this.value15 = value15;
        this.value16 = value16;
        this.value17 = value17;
        this.value18 = value18;
        this.value19 = value19;
    }

    public bool IsT0 => caseIndex == 1;

    public T0 AsT0 => caseIndex == 1
        ? value0
        : throw InvalidCase(0);

    public bool IsT1 => caseIndex == 2;

    public T1 AsT1 => caseIndex == 2
        ? value1
        : throw InvalidCase(1);

    public bool IsT2 => caseIndex == 3;

    public T2 AsT2 => caseIndex == 3
        ? value2
        : throw InvalidCase(2);

    public bool IsT3 => caseIndex == 4;

    public T3 AsT3 => caseIndex == 4
        ? value3
        : throw InvalidCase(3);

    public bool IsT4 => caseIndex == 5;

    public T4 AsT4 => caseIndex == 5
        ? value4
        : throw InvalidCase(4);

    public bool IsT5 => caseIndex == 6;

    public T5 AsT5 => caseIndex == 6
        ? value5
        : throw InvalidCase(5);

    public bool IsT6 => caseIndex == 7;

    public T6 AsT6 => caseIndex == 7
        ? value6
        : throw InvalidCase(6);

    public bool IsT7 => caseIndex == 8;

    public T7 AsT7 => caseIndex == 8
        ? value7
        : throw InvalidCase(7);

    public bool IsT8 => caseIndex == 9;

    public T8 AsT8 => caseIndex == 9
        ? value8
        : throw InvalidCase(8);

    public bool IsT9 => caseIndex == 10;

    public T9 AsT9 => caseIndex == 10
        ? value9
        : throw InvalidCase(9);

    public bool IsT10 => caseIndex == 11;

    public T10 AsT10 => caseIndex == 11
        ? value10
        : throw InvalidCase(10);

    public bool IsT11 => caseIndex == 12;

    public T11 AsT11 => caseIndex == 12
        ? value11
        : throw InvalidCase(11);

    public bool IsT12 => caseIndex == 13;

    public T12 AsT12 => caseIndex == 13
        ? value12
        : throw InvalidCase(12);

    public bool IsT13 => caseIndex == 14;

    public T13 AsT13 => caseIndex == 14
        ? value13
        : throw InvalidCase(13);

    public bool IsT14 => caseIndex == 15;

    public T14 AsT14 => caseIndex == 15
        ? value14
        : throw InvalidCase(14);

    public bool IsT15 => caseIndex == 16;

    public T15 AsT15 => caseIndex == 16
        ? value15
        : throw InvalidCase(15);

    public bool IsT16 => caseIndex == 17;

    public T16 AsT16 => caseIndex == 17
        ? value16
        : throw InvalidCase(16);

    public bool IsT17 => caseIndex == 18;

    public T17 AsT17 => caseIndex == 18
        ? value17
        : throw InvalidCase(17);

    public bool IsT18 => caseIndex == 19;

    public T18 AsT18 => caseIndex == 19
        ? value18
        : throw InvalidCase(18);

    public bool IsT19 => caseIndex == 20;

    public T19 AsT19 => caseIndex == 20
        ? value19
        : throw InvalidCase(19);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19> FromT0(T0 value) =>
        new(1, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19> FromT1(T1 value) =>
        new(2, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19> FromT2(T2 value) =>
        new(3, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19> FromT3(T3 value) =>
        new(4, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19> FromT4(T4 value) =>
        new(5, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19> FromT5(T5 value) =>
        new(6, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19> FromT6(T6 value) =>
        new(7, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19> FromT7(T7 value) =>
        new(8, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19> FromT8(T8 value) =>
        new(9, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19> FromT9(T9 value) =>
        new(10, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19> FromT10(T10 value) =>
        new(11, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19> FromT11(T11 value) =>
        new(12, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19> FromT12(T12 value) =>
        new(13, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19> FromT13(T13 value) =>
        new(14, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19> FromT14(T14 value) =>
        new(15, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19> FromT15(T15 value) =>
        new(16, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19> FromT16(T16 value) =>
        new(17, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19> FromT17(T17 value) =>
        new(18, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19> FromT18(T18 value) =>
        new(19, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19> FromT19(T19 value) =>
        new(20, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value);

    public TResult Match<TResult>(
        Func<T0, TResult> onT0,
        Func<T1, TResult> onT1,
        Func<T2, TResult> onT2,
        Func<T3, TResult> onT3,
        Func<T4, TResult> onT4,
        Func<T5, TResult> onT5,
        Func<T6, TResult> onT6,
        Func<T7, TResult> onT7,
        Func<T8, TResult> onT8,
        Func<T9, TResult> onT9,
        Func<T10, TResult> onT10,
        Func<T11, TResult> onT11,
        Func<T12, TResult> onT12,
        Func<T13, TResult> onT13,
        Func<T14, TResult> onT14,
        Func<T15, TResult> onT15,
        Func<T16, TResult> onT16,
        Func<T17, TResult> onT17,
        Func<T18, TResult> onT18,
        Func<T19, TResult> onT19)
    {
        ArgumentNullException.ThrowIfNull(onT0);
        ArgumentNullException.ThrowIfNull(onT1);
        ArgumentNullException.ThrowIfNull(onT2);
        ArgumentNullException.ThrowIfNull(onT3);
        ArgumentNullException.ThrowIfNull(onT4);
        ArgumentNullException.ThrowIfNull(onT5);
        ArgumentNullException.ThrowIfNull(onT6);
        ArgumentNullException.ThrowIfNull(onT7);
        ArgumentNullException.ThrowIfNull(onT8);
        ArgumentNullException.ThrowIfNull(onT9);
        ArgumentNullException.ThrowIfNull(onT10);
        ArgumentNullException.ThrowIfNull(onT11);
        ArgumentNullException.ThrowIfNull(onT12);
        ArgumentNullException.ThrowIfNull(onT13);
        ArgumentNullException.ThrowIfNull(onT14);
        ArgumentNullException.ThrowIfNull(onT15);
        ArgumentNullException.ThrowIfNull(onT16);
        ArgumentNullException.ThrowIfNull(onT17);
        ArgumentNullException.ThrowIfNull(onT18);
        ArgumentNullException.ThrowIfNull(onT19);
        return caseIndex switch
        {
            1 => onT0(value0),
            2 => onT1(value1),
            3 => onT2(value2),
            4 => onT3(value3),
            5 => onT4(value4),
            6 => onT5(value5),
            7 => onT6(value6),
            8 => onT7(value7),
            9 => onT8(value8),
            10 => onT9(value9),
            11 => onT10(value10),
            12 => onT11(value11),
            13 => onT12(value12),
            14 => onT13(value13),
            15 => onT14(value14),
            16 => onT15(value15),
            17 => onT16(value16),
            18 => onT17(value17),
            19 => onT18(value18),
            20 => onT19(value19),
            _ => throw InvalidCaseForOperation(),
        };
    }

    public void Switch(
        Action<T0> onT0,
        Action<T1> onT1,
        Action<T2> onT2,
        Action<T3> onT3,
        Action<T4> onT4,
        Action<T5> onT5,
        Action<T6> onT6,
        Action<T7> onT7,
        Action<T8> onT8,
        Action<T9> onT9,
        Action<T10> onT10,
        Action<T11> onT11,
        Action<T12> onT12,
        Action<T13> onT13,
        Action<T14> onT14,
        Action<T15> onT15,
        Action<T16> onT16,
        Action<T17> onT17,
        Action<T18> onT18,
        Action<T19> onT19)
    {
        ArgumentNullException.ThrowIfNull(onT0);
        ArgumentNullException.ThrowIfNull(onT1);
        ArgumentNullException.ThrowIfNull(onT2);
        ArgumentNullException.ThrowIfNull(onT3);
        ArgumentNullException.ThrowIfNull(onT4);
        ArgumentNullException.ThrowIfNull(onT5);
        ArgumentNullException.ThrowIfNull(onT6);
        ArgumentNullException.ThrowIfNull(onT7);
        ArgumentNullException.ThrowIfNull(onT8);
        ArgumentNullException.ThrowIfNull(onT9);
        ArgumentNullException.ThrowIfNull(onT10);
        ArgumentNullException.ThrowIfNull(onT11);
        ArgumentNullException.ThrowIfNull(onT12);
        ArgumentNullException.ThrowIfNull(onT13);
        ArgumentNullException.ThrowIfNull(onT14);
        ArgumentNullException.ThrowIfNull(onT15);
        ArgumentNullException.ThrowIfNull(onT16);
        ArgumentNullException.ThrowIfNull(onT17);
        ArgumentNullException.ThrowIfNull(onT18);
        ArgumentNullException.ThrowIfNull(onT19);
        switch (caseIndex)
        {
            case 1:
                onT0(value0);
                return;
            case 2:
                onT1(value1);
                return;
            case 3:
                onT2(value2);
                return;
            case 4:
                onT3(value3);
                return;
            case 5:
                onT4(value4);
                return;
            case 6:
                onT5(value5);
                return;
            case 7:
                onT6(value6);
                return;
            case 8:
                onT7(value7);
                return;
            case 9:
                onT8(value8);
                return;
            case 10:
                onT9(value9);
                return;
            case 11:
                onT10(value10);
                return;
            case 12:
                onT11(value11);
                return;
            case 13:
                onT12(value12);
                return;
            case 14:
                onT13(value13);
                return;
            case 15:
                onT14(value14);
                return;
            case 16:
                onT15(value15);
                return;
            case 17:
                onT16(value16);
                return;
            case 18:
                onT17(value17);
                return;
            case 19:
                onT18(value18);
                return;
            case 20:
                onT19(value19);
                return;
            default:
                throw InvalidCaseForOperation();
        }
    }

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19>(T0 value) =>
        FromT0(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19>(T1 value) =>
        FromT1(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19>(T2 value) =>
        FromT2(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19>(T3 value) =>
        FromT3(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19>(T4 value) =>
        FromT4(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19>(T5 value) =>
        FromT5(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19>(T6 value) =>
        FromT6(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19>(T7 value) =>
        FromT7(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19>(T8 value) =>
        FromT8(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19>(T9 value) =>
        FromT9(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19>(T10 value) =>
        FromT10(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19>(T11 value) =>
        FromT11(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19>(T12 value) =>
        FromT12(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19>(T13 value) =>
        FromT13(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19>(T14 value) =>
        FromT14(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19>(T15 value) =>
        FromT15(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19>(T16 value) =>
        FromT16(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19>(T17 value) =>
        FromT17(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19>(T18 value) =>
        FromT18(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19>(T19 value) =>
        FromT19(value);

    public bool Equals(BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19> other) =>
        caseIndex == other.caseIndex
        && caseIndex switch
        {
            0 => true,
            1 => EqualityComparer<T0>.Default.Equals(value0, other.value0),
            2 => EqualityComparer<T1>.Default.Equals(value1, other.value1),
            3 => EqualityComparer<T2>.Default.Equals(value2, other.value2),
            4 => EqualityComparer<T3>.Default.Equals(value3, other.value3),
            5 => EqualityComparer<T4>.Default.Equals(value4, other.value4),
            6 => EqualityComparer<T5>.Default.Equals(value5, other.value5),
            7 => EqualityComparer<T6>.Default.Equals(value6, other.value6),
            8 => EqualityComparer<T7>.Default.Equals(value7, other.value7),
            9 => EqualityComparer<T8>.Default.Equals(value8, other.value8),
            10 => EqualityComparer<T9>.Default.Equals(value9, other.value9),
            11 => EqualityComparer<T10>.Default.Equals(value10, other.value10),
            12 => EqualityComparer<T11>.Default.Equals(value11, other.value11),
            13 => EqualityComparer<T12>.Default.Equals(value12, other.value12),
            14 => EqualityComparer<T13>.Default.Equals(value13, other.value13),
            15 => EqualityComparer<T14>.Default.Equals(value14, other.value14),
            16 => EqualityComparer<T15>.Default.Equals(value15, other.value15),
            17 => EqualityComparer<T16>.Default.Equals(value16, other.value16),
            18 => EqualityComparer<T17>.Default.Equals(value17, other.value17),
            19 => EqualityComparer<T18>.Default.Equals(value18, other.value18),
            20 => EqualityComparer<T19>.Default.Equals(value19, other.value19),
            _ => false,
        };

    public override bool Equals(object? obj) =>
        obj is BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19> other && Equals(other);

    public override int GetHashCode() =>
        caseIndex switch
        {
            0 => 0,
            1 => HashCode.Combine(1, EqualityComparer<T0>.Default.GetHashCode(value0!)),
            2 => HashCode.Combine(2, EqualityComparer<T1>.Default.GetHashCode(value1!)),
            3 => HashCode.Combine(3, EqualityComparer<T2>.Default.GetHashCode(value2!)),
            4 => HashCode.Combine(4, EqualityComparer<T3>.Default.GetHashCode(value3!)),
            5 => HashCode.Combine(5, EqualityComparer<T4>.Default.GetHashCode(value4!)),
            6 => HashCode.Combine(6, EqualityComparer<T5>.Default.GetHashCode(value5!)),
            7 => HashCode.Combine(7, EqualityComparer<T6>.Default.GetHashCode(value6!)),
            8 => HashCode.Combine(8, EqualityComparer<T7>.Default.GetHashCode(value7!)),
            9 => HashCode.Combine(9, EqualityComparer<T8>.Default.GetHashCode(value8!)),
            10 => HashCode.Combine(10, EqualityComparer<T9>.Default.GetHashCode(value9!)),
            11 => HashCode.Combine(11, EqualityComparer<T10>.Default.GetHashCode(value10!)),
            12 => HashCode.Combine(12, EqualityComparer<T11>.Default.GetHashCode(value11!)),
            13 => HashCode.Combine(13, EqualityComparer<T12>.Default.GetHashCode(value12!)),
            14 => HashCode.Combine(14, EqualityComparer<T13>.Default.GetHashCode(value13!)),
            15 => HashCode.Combine(15, EqualityComparer<T14>.Default.GetHashCode(value14!)),
            16 => HashCode.Combine(16, EqualityComparer<T15>.Default.GetHashCode(value15!)),
            17 => HashCode.Combine(17, EqualityComparer<T16>.Default.GetHashCode(value16!)),
            18 => HashCode.Combine(18, EqualityComparer<T17>.Default.GetHashCode(value17!)),
            19 => HashCode.Combine(19, EqualityComparer<T18>.Default.GetHashCode(value18!)),
            20 => HashCode.Combine(20, EqualityComparer<T19>.Default.GetHashCode(value19!)),
            _ => 0,
        };

    public static bool operator ==(BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19> left, BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19> right) =>
        left.Equals(right);

    public static bool operator !=(BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19> left, BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19> right) =>
        !left.Equals(right);

    internal int ActiveCaseForCodec => caseIndex switch
    {
        1 => 0,
        2 => 1,
        3 => 2,
        4 => 3,
        5 => 4,
        6 => 5,
        7 => 6,
        8 => 7,
        9 => 8,
        10 => 9,
        11 => 10,
        12 => 11,
        13 => 12,
        14 => 13,
        15 => 14,
        16 => 15,
        17 => 16,
        18 => 17,
        19 => 18,
        20 => 19,
        _ => throw InvalidCaseForOperation(),
    };

    internal object? ValueForCodec => caseIndex switch
    {
        1 => value0,
        2 => value1,
        3 => value2,
        4 => value3,
        5 => value4,
        6 => value5,
        7 => value6,
        8 => value7,
        9 => value8,
        10 => value9,
        11 => value10,
        12 => value11,
        13 => value12,
        14 => value13,
        15 => value14,
        16 => value15,
        17 => value16,
        18 => value17,
        19 => value18,
        20 => value19,
        _ => throw InvalidCaseForOperation(),
    };

    private InvalidOperationException InvalidCase(int requested) =>
        new(
            caseIndex == 0
                ? "The BAML union is uninitialized."
                : $"The BAML union does not contain T{requested}.");

    private InvalidOperationException InvalidCaseForOperation() =>
        new("The BAML union is uninitialized.");
}

public readonly struct BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20> : IEquatable<BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20>>
{
    private readonly byte caseIndex;
    private readonly T0 value0;
    private readonly T1 value1;
    private readonly T2 value2;
    private readonly T3 value3;
    private readonly T4 value4;
    private readonly T5 value5;
    private readonly T6 value6;
    private readonly T7 value7;
    private readonly T8 value8;
    private readonly T9 value9;
    private readonly T10 value10;
    private readonly T11 value11;
    private readonly T12 value12;
    private readonly T13 value13;
    private readonly T14 value14;
    private readonly T15 value15;
    private readonly T16 value16;
    private readonly T17 value17;
    private readonly T18 value18;
    private readonly T19 value19;
    private readonly T20 value20;

    private BamlUnion(byte caseIndex, T0 value0, T1 value1, T2 value2, T3 value3, T4 value4, T5 value5, T6 value6, T7 value7, T8 value8, T9 value9, T10 value10, T11 value11, T12 value12, T13 value13, T14 value14, T15 value15, T16 value16, T17 value17, T18 value18, T19 value19, T20 value20)
    {
        this.caseIndex = caseIndex;
        this.value0 = value0;
        this.value1 = value1;
        this.value2 = value2;
        this.value3 = value3;
        this.value4 = value4;
        this.value5 = value5;
        this.value6 = value6;
        this.value7 = value7;
        this.value8 = value8;
        this.value9 = value9;
        this.value10 = value10;
        this.value11 = value11;
        this.value12 = value12;
        this.value13 = value13;
        this.value14 = value14;
        this.value15 = value15;
        this.value16 = value16;
        this.value17 = value17;
        this.value18 = value18;
        this.value19 = value19;
        this.value20 = value20;
    }

    public bool IsT0 => caseIndex == 1;

    public T0 AsT0 => caseIndex == 1
        ? value0
        : throw InvalidCase(0);

    public bool IsT1 => caseIndex == 2;

    public T1 AsT1 => caseIndex == 2
        ? value1
        : throw InvalidCase(1);

    public bool IsT2 => caseIndex == 3;

    public T2 AsT2 => caseIndex == 3
        ? value2
        : throw InvalidCase(2);

    public bool IsT3 => caseIndex == 4;

    public T3 AsT3 => caseIndex == 4
        ? value3
        : throw InvalidCase(3);

    public bool IsT4 => caseIndex == 5;

    public T4 AsT4 => caseIndex == 5
        ? value4
        : throw InvalidCase(4);

    public bool IsT5 => caseIndex == 6;

    public T5 AsT5 => caseIndex == 6
        ? value5
        : throw InvalidCase(5);

    public bool IsT6 => caseIndex == 7;

    public T6 AsT6 => caseIndex == 7
        ? value6
        : throw InvalidCase(6);

    public bool IsT7 => caseIndex == 8;

    public T7 AsT7 => caseIndex == 8
        ? value7
        : throw InvalidCase(7);

    public bool IsT8 => caseIndex == 9;

    public T8 AsT8 => caseIndex == 9
        ? value8
        : throw InvalidCase(8);

    public bool IsT9 => caseIndex == 10;

    public T9 AsT9 => caseIndex == 10
        ? value9
        : throw InvalidCase(9);

    public bool IsT10 => caseIndex == 11;

    public T10 AsT10 => caseIndex == 11
        ? value10
        : throw InvalidCase(10);

    public bool IsT11 => caseIndex == 12;

    public T11 AsT11 => caseIndex == 12
        ? value11
        : throw InvalidCase(11);

    public bool IsT12 => caseIndex == 13;

    public T12 AsT12 => caseIndex == 13
        ? value12
        : throw InvalidCase(12);

    public bool IsT13 => caseIndex == 14;

    public T13 AsT13 => caseIndex == 14
        ? value13
        : throw InvalidCase(13);

    public bool IsT14 => caseIndex == 15;

    public T14 AsT14 => caseIndex == 15
        ? value14
        : throw InvalidCase(14);

    public bool IsT15 => caseIndex == 16;

    public T15 AsT15 => caseIndex == 16
        ? value15
        : throw InvalidCase(15);

    public bool IsT16 => caseIndex == 17;

    public T16 AsT16 => caseIndex == 17
        ? value16
        : throw InvalidCase(16);

    public bool IsT17 => caseIndex == 18;

    public T17 AsT17 => caseIndex == 18
        ? value17
        : throw InvalidCase(17);

    public bool IsT18 => caseIndex == 19;

    public T18 AsT18 => caseIndex == 19
        ? value18
        : throw InvalidCase(18);

    public bool IsT19 => caseIndex == 20;

    public T19 AsT19 => caseIndex == 20
        ? value19
        : throw InvalidCase(19);

    public bool IsT20 => caseIndex == 21;

    public T20 AsT20 => caseIndex == 21
        ? value20
        : throw InvalidCase(20);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20> FromT0(T0 value) =>
        new(1, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20> FromT1(T1 value) =>
        new(2, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20> FromT2(T2 value) =>
        new(3, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20> FromT3(T3 value) =>
        new(4, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20> FromT4(T4 value) =>
        new(5, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20> FromT5(T5 value) =>
        new(6, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20> FromT6(T6 value) =>
        new(7, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20> FromT7(T7 value) =>
        new(8, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20> FromT8(T8 value) =>
        new(9, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20> FromT9(T9 value) =>
        new(10, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20> FromT10(T10 value) =>
        new(11, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20> FromT11(T11 value) =>
        new(12, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20> FromT12(T12 value) =>
        new(13, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20> FromT13(T13 value) =>
        new(14, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20> FromT14(T14 value) =>
        new(15, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20> FromT15(T15 value) =>
        new(16, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20> FromT16(T16 value) =>
        new(17, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20> FromT17(T17 value) =>
        new(18, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20> FromT18(T18 value) =>
        new(19, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20> FromT19(T19 value) =>
        new(20, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20> FromT20(T20 value) =>
        new(21, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value);

    public TResult Match<TResult>(
        Func<T0, TResult> onT0,
        Func<T1, TResult> onT1,
        Func<T2, TResult> onT2,
        Func<T3, TResult> onT3,
        Func<T4, TResult> onT4,
        Func<T5, TResult> onT5,
        Func<T6, TResult> onT6,
        Func<T7, TResult> onT7,
        Func<T8, TResult> onT8,
        Func<T9, TResult> onT9,
        Func<T10, TResult> onT10,
        Func<T11, TResult> onT11,
        Func<T12, TResult> onT12,
        Func<T13, TResult> onT13,
        Func<T14, TResult> onT14,
        Func<T15, TResult> onT15,
        Func<T16, TResult> onT16,
        Func<T17, TResult> onT17,
        Func<T18, TResult> onT18,
        Func<T19, TResult> onT19,
        Func<T20, TResult> onT20)
    {
        ArgumentNullException.ThrowIfNull(onT0);
        ArgumentNullException.ThrowIfNull(onT1);
        ArgumentNullException.ThrowIfNull(onT2);
        ArgumentNullException.ThrowIfNull(onT3);
        ArgumentNullException.ThrowIfNull(onT4);
        ArgumentNullException.ThrowIfNull(onT5);
        ArgumentNullException.ThrowIfNull(onT6);
        ArgumentNullException.ThrowIfNull(onT7);
        ArgumentNullException.ThrowIfNull(onT8);
        ArgumentNullException.ThrowIfNull(onT9);
        ArgumentNullException.ThrowIfNull(onT10);
        ArgumentNullException.ThrowIfNull(onT11);
        ArgumentNullException.ThrowIfNull(onT12);
        ArgumentNullException.ThrowIfNull(onT13);
        ArgumentNullException.ThrowIfNull(onT14);
        ArgumentNullException.ThrowIfNull(onT15);
        ArgumentNullException.ThrowIfNull(onT16);
        ArgumentNullException.ThrowIfNull(onT17);
        ArgumentNullException.ThrowIfNull(onT18);
        ArgumentNullException.ThrowIfNull(onT19);
        ArgumentNullException.ThrowIfNull(onT20);
        return caseIndex switch
        {
            1 => onT0(value0),
            2 => onT1(value1),
            3 => onT2(value2),
            4 => onT3(value3),
            5 => onT4(value4),
            6 => onT5(value5),
            7 => onT6(value6),
            8 => onT7(value7),
            9 => onT8(value8),
            10 => onT9(value9),
            11 => onT10(value10),
            12 => onT11(value11),
            13 => onT12(value12),
            14 => onT13(value13),
            15 => onT14(value14),
            16 => onT15(value15),
            17 => onT16(value16),
            18 => onT17(value17),
            19 => onT18(value18),
            20 => onT19(value19),
            21 => onT20(value20),
            _ => throw InvalidCaseForOperation(),
        };
    }

    public void Switch(
        Action<T0> onT0,
        Action<T1> onT1,
        Action<T2> onT2,
        Action<T3> onT3,
        Action<T4> onT4,
        Action<T5> onT5,
        Action<T6> onT6,
        Action<T7> onT7,
        Action<T8> onT8,
        Action<T9> onT9,
        Action<T10> onT10,
        Action<T11> onT11,
        Action<T12> onT12,
        Action<T13> onT13,
        Action<T14> onT14,
        Action<T15> onT15,
        Action<T16> onT16,
        Action<T17> onT17,
        Action<T18> onT18,
        Action<T19> onT19,
        Action<T20> onT20)
    {
        ArgumentNullException.ThrowIfNull(onT0);
        ArgumentNullException.ThrowIfNull(onT1);
        ArgumentNullException.ThrowIfNull(onT2);
        ArgumentNullException.ThrowIfNull(onT3);
        ArgumentNullException.ThrowIfNull(onT4);
        ArgumentNullException.ThrowIfNull(onT5);
        ArgumentNullException.ThrowIfNull(onT6);
        ArgumentNullException.ThrowIfNull(onT7);
        ArgumentNullException.ThrowIfNull(onT8);
        ArgumentNullException.ThrowIfNull(onT9);
        ArgumentNullException.ThrowIfNull(onT10);
        ArgumentNullException.ThrowIfNull(onT11);
        ArgumentNullException.ThrowIfNull(onT12);
        ArgumentNullException.ThrowIfNull(onT13);
        ArgumentNullException.ThrowIfNull(onT14);
        ArgumentNullException.ThrowIfNull(onT15);
        ArgumentNullException.ThrowIfNull(onT16);
        ArgumentNullException.ThrowIfNull(onT17);
        ArgumentNullException.ThrowIfNull(onT18);
        ArgumentNullException.ThrowIfNull(onT19);
        ArgumentNullException.ThrowIfNull(onT20);
        switch (caseIndex)
        {
            case 1:
                onT0(value0);
                return;
            case 2:
                onT1(value1);
                return;
            case 3:
                onT2(value2);
                return;
            case 4:
                onT3(value3);
                return;
            case 5:
                onT4(value4);
                return;
            case 6:
                onT5(value5);
                return;
            case 7:
                onT6(value6);
                return;
            case 8:
                onT7(value7);
                return;
            case 9:
                onT8(value8);
                return;
            case 10:
                onT9(value9);
                return;
            case 11:
                onT10(value10);
                return;
            case 12:
                onT11(value11);
                return;
            case 13:
                onT12(value12);
                return;
            case 14:
                onT13(value13);
                return;
            case 15:
                onT14(value14);
                return;
            case 16:
                onT15(value15);
                return;
            case 17:
                onT16(value16);
                return;
            case 18:
                onT17(value17);
                return;
            case 19:
                onT18(value18);
                return;
            case 20:
                onT19(value19);
                return;
            case 21:
                onT20(value20);
                return;
            default:
                throw InvalidCaseForOperation();
        }
    }

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20>(T0 value) =>
        FromT0(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20>(T1 value) =>
        FromT1(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20>(T2 value) =>
        FromT2(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20>(T3 value) =>
        FromT3(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20>(T4 value) =>
        FromT4(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20>(T5 value) =>
        FromT5(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20>(T6 value) =>
        FromT6(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20>(T7 value) =>
        FromT7(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20>(T8 value) =>
        FromT8(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20>(T9 value) =>
        FromT9(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20>(T10 value) =>
        FromT10(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20>(T11 value) =>
        FromT11(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20>(T12 value) =>
        FromT12(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20>(T13 value) =>
        FromT13(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20>(T14 value) =>
        FromT14(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20>(T15 value) =>
        FromT15(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20>(T16 value) =>
        FromT16(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20>(T17 value) =>
        FromT17(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20>(T18 value) =>
        FromT18(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20>(T19 value) =>
        FromT19(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20>(T20 value) =>
        FromT20(value);

    public bool Equals(BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20> other) =>
        caseIndex == other.caseIndex
        && caseIndex switch
        {
            0 => true,
            1 => EqualityComparer<T0>.Default.Equals(value0, other.value0),
            2 => EqualityComparer<T1>.Default.Equals(value1, other.value1),
            3 => EqualityComparer<T2>.Default.Equals(value2, other.value2),
            4 => EqualityComparer<T3>.Default.Equals(value3, other.value3),
            5 => EqualityComparer<T4>.Default.Equals(value4, other.value4),
            6 => EqualityComparer<T5>.Default.Equals(value5, other.value5),
            7 => EqualityComparer<T6>.Default.Equals(value6, other.value6),
            8 => EqualityComparer<T7>.Default.Equals(value7, other.value7),
            9 => EqualityComparer<T8>.Default.Equals(value8, other.value8),
            10 => EqualityComparer<T9>.Default.Equals(value9, other.value9),
            11 => EqualityComparer<T10>.Default.Equals(value10, other.value10),
            12 => EqualityComparer<T11>.Default.Equals(value11, other.value11),
            13 => EqualityComparer<T12>.Default.Equals(value12, other.value12),
            14 => EqualityComparer<T13>.Default.Equals(value13, other.value13),
            15 => EqualityComparer<T14>.Default.Equals(value14, other.value14),
            16 => EqualityComparer<T15>.Default.Equals(value15, other.value15),
            17 => EqualityComparer<T16>.Default.Equals(value16, other.value16),
            18 => EqualityComparer<T17>.Default.Equals(value17, other.value17),
            19 => EqualityComparer<T18>.Default.Equals(value18, other.value18),
            20 => EqualityComparer<T19>.Default.Equals(value19, other.value19),
            21 => EqualityComparer<T20>.Default.Equals(value20, other.value20),
            _ => false,
        };

    public override bool Equals(object? obj) =>
        obj is BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20> other && Equals(other);

    public override int GetHashCode() =>
        caseIndex switch
        {
            0 => 0,
            1 => HashCode.Combine(1, EqualityComparer<T0>.Default.GetHashCode(value0!)),
            2 => HashCode.Combine(2, EqualityComparer<T1>.Default.GetHashCode(value1!)),
            3 => HashCode.Combine(3, EqualityComparer<T2>.Default.GetHashCode(value2!)),
            4 => HashCode.Combine(4, EqualityComparer<T3>.Default.GetHashCode(value3!)),
            5 => HashCode.Combine(5, EqualityComparer<T4>.Default.GetHashCode(value4!)),
            6 => HashCode.Combine(6, EqualityComparer<T5>.Default.GetHashCode(value5!)),
            7 => HashCode.Combine(7, EqualityComparer<T6>.Default.GetHashCode(value6!)),
            8 => HashCode.Combine(8, EqualityComparer<T7>.Default.GetHashCode(value7!)),
            9 => HashCode.Combine(9, EqualityComparer<T8>.Default.GetHashCode(value8!)),
            10 => HashCode.Combine(10, EqualityComparer<T9>.Default.GetHashCode(value9!)),
            11 => HashCode.Combine(11, EqualityComparer<T10>.Default.GetHashCode(value10!)),
            12 => HashCode.Combine(12, EqualityComparer<T11>.Default.GetHashCode(value11!)),
            13 => HashCode.Combine(13, EqualityComparer<T12>.Default.GetHashCode(value12!)),
            14 => HashCode.Combine(14, EqualityComparer<T13>.Default.GetHashCode(value13!)),
            15 => HashCode.Combine(15, EqualityComparer<T14>.Default.GetHashCode(value14!)),
            16 => HashCode.Combine(16, EqualityComparer<T15>.Default.GetHashCode(value15!)),
            17 => HashCode.Combine(17, EqualityComparer<T16>.Default.GetHashCode(value16!)),
            18 => HashCode.Combine(18, EqualityComparer<T17>.Default.GetHashCode(value17!)),
            19 => HashCode.Combine(19, EqualityComparer<T18>.Default.GetHashCode(value18!)),
            20 => HashCode.Combine(20, EqualityComparer<T19>.Default.GetHashCode(value19!)),
            21 => HashCode.Combine(21, EqualityComparer<T20>.Default.GetHashCode(value20!)),
            _ => 0,
        };

    public static bool operator ==(BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20> left, BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20> right) =>
        left.Equals(right);

    public static bool operator !=(BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20> left, BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20> right) =>
        !left.Equals(right);

    internal int ActiveCaseForCodec => caseIndex switch
    {
        1 => 0,
        2 => 1,
        3 => 2,
        4 => 3,
        5 => 4,
        6 => 5,
        7 => 6,
        8 => 7,
        9 => 8,
        10 => 9,
        11 => 10,
        12 => 11,
        13 => 12,
        14 => 13,
        15 => 14,
        16 => 15,
        17 => 16,
        18 => 17,
        19 => 18,
        20 => 19,
        21 => 20,
        _ => throw InvalidCaseForOperation(),
    };

    internal object? ValueForCodec => caseIndex switch
    {
        1 => value0,
        2 => value1,
        3 => value2,
        4 => value3,
        5 => value4,
        6 => value5,
        7 => value6,
        8 => value7,
        9 => value8,
        10 => value9,
        11 => value10,
        12 => value11,
        13 => value12,
        14 => value13,
        15 => value14,
        16 => value15,
        17 => value16,
        18 => value17,
        19 => value18,
        20 => value19,
        21 => value20,
        _ => throw InvalidCaseForOperation(),
    };

    private InvalidOperationException InvalidCase(int requested) =>
        new(
            caseIndex == 0
                ? "The BAML union is uninitialized."
                : $"The BAML union does not contain T{requested}.");

    private InvalidOperationException InvalidCaseForOperation() =>
        new("The BAML union is uninitialized.");
}

public readonly struct BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21> : IEquatable<BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21>>
{
    private readonly byte caseIndex;
    private readonly T0 value0;
    private readonly T1 value1;
    private readonly T2 value2;
    private readonly T3 value3;
    private readonly T4 value4;
    private readonly T5 value5;
    private readonly T6 value6;
    private readonly T7 value7;
    private readonly T8 value8;
    private readonly T9 value9;
    private readonly T10 value10;
    private readonly T11 value11;
    private readonly T12 value12;
    private readonly T13 value13;
    private readonly T14 value14;
    private readonly T15 value15;
    private readonly T16 value16;
    private readonly T17 value17;
    private readonly T18 value18;
    private readonly T19 value19;
    private readonly T20 value20;
    private readonly T21 value21;

    private BamlUnion(byte caseIndex, T0 value0, T1 value1, T2 value2, T3 value3, T4 value4, T5 value5, T6 value6, T7 value7, T8 value8, T9 value9, T10 value10, T11 value11, T12 value12, T13 value13, T14 value14, T15 value15, T16 value16, T17 value17, T18 value18, T19 value19, T20 value20, T21 value21)
    {
        this.caseIndex = caseIndex;
        this.value0 = value0;
        this.value1 = value1;
        this.value2 = value2;
        this.value3 = value3;
        this.value4 = value4;
        this.value5 = value5;
        this.value6 = value6;
        this.value7 = value7;
        this.value8 = value8;
        this.value9 = value9;
        this.value10 = value10;
        this.value11 = value11;
        this.value12 = value12;
        this.value13 = value13;
        this.value14 = value14;
        this.value15 = value15;
        this.value16 = value16;
        this.value17 = value17;
        this.value18 = value18;
        this.value19 = value19;
        this.value20 = value20;
        this.value21 = value21;
    }

    public bool IsT0 => caseIndex == 1;

    public T0 AsT0 => caseIndex == 1
        ? value0
        : throw InvalidCase(0);

    public bool IsT1 => caseIndex == 2;

    public T1 AsT1 => caseIndex == 2
        ? value1
        : throw InvalidCase(1);

    public bool IsT2 => caseIndex == 3;

    public T2 AsT2 => caseIndex == 3
        ? value2
        : throw InvalidCase(2);

    public bool IsT3 => caseIndex == 4;

    public T3 AsT3 => caseIndex == 4
        ? value3
        : throw InvalidCase(3);

    public bool IsT4 => caseIndex == 5;

    public T4 AsT4 => caseIndex == 5
        ? value4
        : throw InvalidCase(4);

    public bool IsT5 => caseIndex == 6;

    public T5 AsT5 => caseIndex == 6
        ? value5
        : throw InvalidCase(5);

    public bool IsT6 => caseIndex == 7;

    public T6 AsT6 => caseIndex == 7
        ? value6
        : throw InvalidCase(6);

    public bool IsT7 => caseIndex == 8;

    public T7 AsT7 => caseIndex == 8
        ? value7
        : throw InvalidCase(7);

    public bool IsT8 => caseIndex == 9;

    public T8 AsT8 => caseIndex == 9
        ? value8
        : throw InvalidCase(8);

    public bool IsT9 => caseIndex == 10;

    public T9 AsT9 => caseIndex == 10
        ? value9
        : throw InvalidCase(9);

    public bool IsT10 => caseIndex == 11;

    public T10 AsT10 => caseIndex == 11
        ? value10
        : throw InvalidCase(10);

    public bool IsT11 => caseIndex == 12;

    public T11 AsT11 => caseIndex == 12
        ? value11
        : throw InvalidCase(11);

    public bool IsT12 => caseIndex == 13;

    public T12 AsT12 => caseIndex == 13
        ? value12
        : throw InvalidCase(12);

    public bool IsT13 => caseIndex == 14;

    public T13 AsT13 => caseIndex == 14
        ? value13
        : throw InvalidCase(13);

    public bool IsT14 => caseIndex == 15;

    public T14 AsT14 => caseIndex == 15
        ? value14
        : throw InvalidCase(14);

    public bool IsT15 => caseIndex == 16;

    public T15 AsT15 => caseIndex == 16
        ? value15
        : throw InvalidCase(15);

    public bool IsT16 => caseIndex == 17;

    public T16 AsT16 => caseIndex == 17
        ? value16
        : throw InvalidCase(16);

    public bool IsT17 => caseIndex == 18;

    public T17 AsT17 => caseIndex == 18
        ? value17
        : throw InvalidCase(17);

    public bool IsT18 => caseIndex == 19;

    public T18 AsT18 => caseIndex == 19
        ? value18
        : throw InvalidCase(18);

    public bool IsT19 => caseIndex == 20;

    public T19 AsT19 => caseIndex == 20
        ? value19
        : throw InvalidCase(19);

    public bool IsT20 => caseIndex == 21;

    public T20 AsT20 => caseIndex == 21
        ? value20
        : throw InvalidCase(20);

    public bool IsT21 => caseIndex == 22;

    public T21 AsT21 => caseIndex == 22
        ? value21
        : throw InvalidCase(21);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21> FromT0(T0 value) =>
        new(1, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21> FromT1(T1 value) =>
        new(2, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21> FromT2(T2 value) =>
        new(3, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21> FromT3(T3 value) =>
        new(4, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21> FromT4(T4 value) =>
        new(5, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21> FromT5(T5 value) =>
        new(6, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21> FromT6(T6 value) =>
        new(7, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21> FromT7(T7 value) =>
        new(8, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21> FromT8(T8 value) =>
        new(9, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21> FromT9(T9 value) =>
        new(10, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21> FromT10(T10 value) =>
        new(11, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21> FromT11(T11 value) =>
        new(12, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21> FromT12(T12 value) =>
        new(13, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21> FromT13(T13 value) =>
        new(14, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21> FromT14(T14 value) =>
        new(15, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21> FromT15(T15 value) =>
        new(16, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21> FromT16(T16 value) =>
        new(17, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21> FromT17(T17 value) =>
        new(18, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21> FromT18(T18 value) =>
        new(19, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21> FromT19(T19 value) =>
        new(20, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21> FromT20(T20 value) =>
        new(21, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21> FromT21(T21 value) =>
        new(22, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value);

    public TResult Match<TResult>(
        Func<T0, TResult> onT0,
        Func<T1, TResult> onT1,
        Func<T2, TResult> onT2,
        Func<T3, TResult> onT3,
        Func<T4, TResult> onT4,
        Func<T5, TResult> onT5,
        Func<T6, TResult> onT6,
        Func<T7, TResult> onT7,
        Func<T8, TResult> onT8,
        Func<T9, TResult> onT9,
        Func<T10, TResult> onT10,
        Func<T11, TResult> onT11,
        Func<T12, TResult> onT12,
        Func<T13, TResult> onT13,
        Func<T14, TResult> onT14,
        Func<T15, TResult> onT15,
        Func<T16, TResult> onT16,
        Func<T17, TResult> onT17,
        Func<T18, TResult> onT18,
        Func<T19, TResult> onT19,
        Func<T20, TResult> onT20,
        Func<T21, TResult> onT21)
    {
        ArgumentNullException.ThrowIfNull(onT0);
        ArgumentNullException.ThrowIfNull(onT1);
        ArgumentNullException.ThrowIfNull(onT2);
        ArgumentNullException.ThrowIfNull(onT3);
        ArgumentNullException.ThrowIfNull(onT4);
        ArgumentNullException.ThrowIfNull(onT5);
        ArgumentNullException.ThrowIfNull(onT6);
        ArgumentNullException.ThrowIfNull(onT7);
        ArgumentNullException.ThrowIfNull(onT8);
        ArgumentNullException.ThrowIfNull(onT9);
        ArgumentNullException.ThrowIfNull(onT10);
        ArgumentNullException.ThrowIfNull(onT11);
        ArgumentNullException.ThrowIfNull(onT12);
        ArgumentNullException.ThrowIfNull(onT13);
        ArgumentNullException.ThrowIfNull(onT14);
        ArgumentNullException.ThrowIfNull(onT15);
        ArgumentNullException.ThrowIfNull(onT16);
        ArgumentNullException.ThrowIfNull(onT17);
        ArgumentNullException.ThrowIfNull(onT18);
        ArgumentNullException.ThrowIfNull(onT19);
        ArgumentNullException.ThrowIfNull(onT20);
        ArgumentNullException.ThrowIfNull(onT21);
        return caseIndex switch
        {
            1 => onT0(value0),
            2 => onT1(value1),
            3 => onT2(value2),
            4 => onT3(value3),
            5 => onT4(value4),
            6 => onT5(value5),
            7 => onT6(value6),
            8 => onT7(value7),
            9 => onT8(value8),
            10 => onT9(value9),
            11 => onT10(value10),
            12 => onT11(value11),
            13 => onT12(value12),
            14 => onT13(value13),
            15 => onT14(value14),
            16 => onT15(value15),
            17 => onT16(value16),
            18 => onT17(value17),
            19 => onT18(value18),
            20 => onT19(value19),
            21 => onT20(value20),
            22 => onT21(value21),
            _ => throw InvalidCaseForOperation(),
        };
    }

    public void Switch(
        Action<T0> onT0,
        Action<T1> onT1,
        Action<T2> onT2,
        Action<T3> onT3,
        Action<T4> onT4,
        Action<T5> onT5,
        Action<T6> onT6,
        Action<T7> onT7,
        Action<T8> onT8,
        Action<T9> onT9,
        Action<T10> onT10,
        Action<T11> onT11,
        Action<T12> onT12,
        Action<T13> onT13,
        Action<T14> onT14,
        Action<T15> onT15,
        Action<T16> onT16,
        Action<T17> onT17,
        Action<T18> onT18,
        Action<T19> onT19,
        Action<T20> onT20,
        Action<T21> onT21)
    {
        ArgumentNullException.ThrowIfNull(onT0);
        ArgumentNullException.ThrowIfNull(onT1);
        ArgumentNullException.ThrowIfNull(onT2);
        ArgumentNullException.ThrowIfNull(onT3);
        ArgumentNullException.ThrowIfNull(onT4);
        ArgumentNullException.ThrowIfNull(onT5);
        ArgumentNullException.ThrowIfNull(onT6);
        ArgumentNullException.ThrowIfNull(onT7);
        ArgumentNullException.ThrowIfNull(onT8);
        ArgumentNullException.ThrowIfNull(onT9);
        ArgumentNullException.ThrowIfNull(onT10);
        ArgumentNullException.ThrowIfNull(onT11);
        ArgumentNullException.ThrowIfNull(onT12);
        ArgumentNullException.ThrowIfNull(onT13);
        ArgumentNullException.ThrowIfNull(onT14);
        ArgumentNullException.ThrowIfNull(onT15);
        ArgumentNullException.ThrowIfNull(onT16);
        ArgumentNullException.ThrowIfNull(onT17);
        ArgumentNullException.ThrowIfNull(onT18);
        ArgumentNullException.ThrowIfNull(onT19);
        ArgumentNullException.ThrowIfNull(onT20);
        ArgumentNullException.ThrowIfNull(onT21);
        switch (caseIndex)
        {
            case 1:
                onT0(value0);
                return;
            case 2:
                onT1(value1);
                return;
            case 3:
                onT2(value2);
                return;
            case 4:
                onT3(value3);
                return;
            case 5:
                onT4(value4);
                return;
            case 6:
                onT5(value5);
                return;
            case 7:
                onT6(value6);
                return;
            case 8:
                onT7(value7);
                return;
            case 9:
                onT8(value8);
                return;
            case 10:
                onT9(value9);
                return;
            case 11:
                onT10(value10);
                return;
            case 12:
                onT11(value11);
                return;
            case 13:
                onT12(value12);
                return;
            case 14:
                onT13(value13);
                return;
            case 15:
                onT14(value14);
                return;
            case 16:
                onT15(value15);
                return;
            case 17:
                onT16(value16);
                return;
            case 18:
                onT17(value17);
                return;
            case 19:
                onT18(value18);
                return;
            case 20:
                onT19(value19);
                return;
            case 21:
                onT20(value20);
                return;
            case 22:
                onT21(value21);
                return;
            default:
                throw InvalidCaseForOperation();
        }
    }

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21>(T0 value) =>
        FromT0(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21>(T1 value) =>
        FromT1(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21>(T2 value) =>
        FromT2(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21>(T3 value) =>
        FromT3(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21>(T4 value) =>
        FromT4(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21>(T5 value) =>
        FromT5(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21>(T6 value) =>
        FromT6(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21>(T7 value) =>
        FromT7(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21>(T8 value) =>
        FromT8(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21>(T9 value) =>
        FromT9(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21>(T10 value) =>
        FromT10(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21>(T11 value) =>
        FromT11(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21>(T12 value) =>
        FromT12(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21>(T13 value) =>
        FromT13(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21>(T14 value) =>
        FromT14(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21>(T15 value) =>
        FromT15(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21>(T16 value) =>
        FromT16(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21>(T17 value) =>
        FromT17(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21>(T18 value) =>
        FromT18(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21>(T19 value) =>
        FromT19(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21>(T20 value) =>
        FromT20(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21>(T21 value) =>
        FromT21(value);

    public bool Equals(BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21> other) =>
        caseIndex == other.caseIndex
        && caseIndex switch
        {
            0 => true,
            1 => EqualityComparer<T0>.Default.Equals(value0, other.value0),
            2 => EqualityComparer<T1>.Default.Equals(value1, other.value1),
            3 => EqualityComparer<T2>.Default.Equals(value2, other.value2),
            4 => EqualityComparer<T3>.Default.Equals(value3, other.value3),
            5 => EqualityComparer<T4>.Default.Equals(value4, other.value4),
            6 => EqualityComparer<T5>.Default.Equals(value5, other.value5),
            7 => EqualityComparer<T6>.Default.Equals(value6, other.value6),
            8 => EqualityComparer<T7>.Default.Equals(value7, other.value7),
            9 => EqualityComparer<T8>.Default.Equals(value8, other.value8),
            10 => EqualityComparer<T9>.Default.Equals(value9, other.value9),
            11 => EqualityComparer<T10>.Default.Equals(value10, other.value10),
            12 => EqualityComparer<T11>.Default.Equals(value11, other.value11),
            13 => EqualityComparer<T12>.Default.Equals(value12, other.value12),
            14 => EqualityComparer<T13>.Default.Equals(value13, other.value13),
            15 => EqualityComparer<T14>.Default.Equals(value14, other.value14),
            16 => EqualityComparer<T15>.Default.Equals(value15, other.value15),
            17 => EqualityComparer<T16>.Default.Equals(value16, other.value16),
            18 => EqualityComparer<T17>.Default.Equals(value17, other.value17),
            19 => EqualityComparer<T18>.Default.Equals(value18, other.value18),
            20 => EqualityComparer<T19>.Default.Equals(value19, other.value19),
            21 => EqualityComparer<T20>.Default.Equals(value20, other.value20),
            22 => EqualityComparer<T21>.Default.Equals(value21, other.value21),
            _ => false,
        };

    public override bool Equals(object? obj) =>
        obj is BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21> other && Equals(other);

    public override int GetHashCode() =>
        caseIndex switch
        {
            0 => 0,
            1 => HashCode.Combine(1, EqualityComparer<T0>.Default.GetHashCode(value0!)),
            2 => HashCode.Combine(2, EqualityComparer<T1>.Default.GetHashCode(value1!)),
            3 => HashCode.Combine(3, EqualityComparer<T2>.Default.GetHashCode(value2!)),
            4 => HashCode.Combine(4, EqualityComparer<T3>.Default.GetHashCode(value3!)),
            5 => HashCode.Combine(5, EqualityComparer<T4>.Default.GetHashCode(value4!)),
            6 => HashCode.Combine(6, EqualityComparer<T5>.Default.GetHashCode(value5!)),
            7 => HashCode.Combine(7, EqualityComparer<T6>.Default.GetHashCode(value6!)),
            8 => HashCode.Combine(8, EqualityComparer<T7>.Default.GetHashCode(value7!)),
            9 => HashCode.Combine(9, EqualityComparer<T8>.Default.GetHashCode(value8!)),
            10 => HashCode.Combine(10, EqualityComparer<T9>.Default.GetHashCode(value9!)),
            11 => HashCode.Combine(11, EqualityComparer<T10>.Default.GetHashCode(value10!)),
            12 => HashCode.Combine(12, EqualityComparer<T11>.Default.GetHashCode(value11!)),
            13 => HashCode.Combine(13, EqualityComparer<T12>.Default.GetHashCode(value12!)),
            14 => HashCode.Combine(14, EqualityComparer<T13>.Default.GetHashCode(value13!)),
            15 => HashCode.Combine(15, EqualityComparer<T14>.Default.GetHashCode(value14!)),
            16 => HashCode.Combine(16, EqualityComparer<T15>.Default.GetHashCode(value15!)),
            17 => HashCode.Combine(17, EqualityComparer<T16>.Default.GetHashCode(value16!)),
            18 => HashCode.Combine(18, EqualityComparer<T17>.Default.GetHashCode(value17!)),
            19 => HashCode.Combine(19, EqualityComparer<T18>.Default.GetHashCode(value18!)),
            20 => HashCode.Combine(20, EqualityComparer<T19>.Default.GetHashCode(value19!)),
            21 => HashCode.Combine(21, EqualityComparer<T20>.Default.GetHashCode(value20!)),
            22 => HashCode.Combine(22, EqualityComparer<T21>.Default.GetHashCode(value21!)),
            _ => 0,
        };

    public static bool operator ==(BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21> left, BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21> right) =>
        left.Equals(right);

    public static bool operator !=(BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21> left, BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21> right) =>
        !left.Equals(right);

    internal int ActiveCaseForCodec => caseIndex switch
    {
        1 => 0,
        2 => 1,
        3 => 2,
        4 => 3,
        5 => 4,
        6 => 5,
        7 => 6,
        8 => 7,
        9 => 8,
        10 => 9,
        11 => 10,
        12 => 11,
        13 => 12,
        14 => 13,
        15 => 14,
        16 => 15,
        17 => 16,
        18 => 17,
        19 => 18,
        20 => 19,
        21 => 20,
        22 => 21,
        _ => throw InvalidCaseForOperation(),
    };

    internal object? ValueForCodec => caseIndex switch
    {
        1 => value0,
        2 => value1,
        3 => value2,
        4 => value3,
        5 => value4,
        6 => value5,
        7 => value6,
        8 => value7,
        9 => value8,
        10 => value9,
        11 => value10,
        12 => value11,
        13 => value12,
        14 => value13,
        15 => value14,
        16 => value15,
        17 => value16,
        18 => value17,
        19 => value18,
        20 => value19,
        21 => value20,
        22 => value21,
        _ => throw InvalidCaseForOperation(),
    };

    private InvalidOperationException InvalidCase(int requested) =>
        new(
            caseIndex == 0
                ? "The BAML union is uninitialized."
                : $"The BAML union does not contain T{requested}.");

    private InvalidOperationException InvalidCaseForOperation() =>
        new("The BAML union is uninitialized.");
}

public readonly struct BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22> : IEquatable<BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22>>
{
    private readonly byte caseIndex;
    private readonly T0 value0;
    private readonly T1 value1;
    private readonly T2 value2;
    private readonly T3 value3;
    private readonly T4 value4;
    private readonly T5 value5;
    private readonly T6 value6;
    private readonly T7 value7;
    private readonly T8 value8;
    private readonly T9 value9;
    private readonly T10 value10;
    private readonly T11 value11;
    private readonly T12 value12;
    private readonly T13 value13;
    private readonly T14 value14;
    private readonly T15 value15;
    private readonly T16 value16;
    private readonly T17 value17;
    private readonly T18 value18;
    private readonly T19 value19;
    private readonly T20 value20;
    private readonly T21 value21;
    private readonly T22 value22;

    private BamlUnion(byte caseIndex, T0 value0, T1 value1, T2 value2, T3 value3, T4 value4, T5 value5, T6 value6, T7 value7, T8 value8, T9 value9, T10 value10, T11 value11, T12 value12, T13 value13, T14 value14, T15 value15, T16 value16, T17 value17, T18 value18, T19 value19, T20 value20, T21 value21, T22 value22)
    {
        this.caseIndex = caseIndex;
        this.value0 = value0;
        this.value1 = value1;
        this.value2 = value2;
        this.value3 = value3;
        this.value4 = value4;
        this.value5 = value5;
        this.value6 = value6;
        this.value7 = value7;
        this.value8 = value8;
        this.value9 = value9;
        this.value10 = value10;
        this.value11 = value11;
        this.value12 = value12;
        this.value13 = value13;
        this.value14 = value14;
        this.value15 = value15;
        this.value16 = value16;
        this.value17 = value17;
        this.value18 = value18;
        this.value19 = value19;
        this.value20 = value20;
        this.value21 = value21;
        this.value22 = value22;
    }

    public bool IsT0 => caseIndex == 1;

    public T0 AsT0 => caseIndex == 1
        ? value0
        : throw InvalidCase(0);

    public bool IsT1 => caseIndex == 2;

    public T1 AsT1 => caseIndex == 2
        ? value1
        : throw InvalidCase(1);

    public bool IsT2 => caseIndex == 3;

    public T2 AsT2 => caseIndex == 3
        ? value2
        : throw InvalidCase(2);

    public bool IsT3 => caseIndex == 4;

    public T3 AsT3 => caseIndex == 4
        ? value3
        : throw InvalidCase(3);

    public bool IsT4 => caseIndex == 5;

    public T4 AsT4 => caseIndex == 5
        ? value4
        : throw InvalidCase(4);

    public bool IsT5 => caseIndex == 6;

    public T5 AsT5 => caseIndex == 6
        ? value5
        : throw InvalidCase(5);

    public bool IsT6 => caseIndex == 7;

    public T6 AsT6 => caseIndex == 7
        ? value6
        : throw InvalidCase(6);

    public bool IsT7 => caseIndex == 8;

    public T7 AsT7 => caseIndex == 8
        ? value7
        : throw InvalidCase(7);

    public bool IsT8 => caseIndex == 9;

    public T8 AsT8 => caseIndex == 9
        ? value8
        : throw InvalidCase(8);

    public bool IsT9 => caseIndex == 10;

    public T9 AsT9 => caseIndex == 10
        ? value9
        : throw InvalidCase(9);

    public bool IsT10 => caseIndex == 11;

    public T10 AsT10 => caseIndex == 11
        ? value10
        : throw InvalidCase(10);

    public bool IsT11 => caseIndex == 12;

    public T11 AsT11 => caseIndex == 12
        ? value11
        : throw InvalidCase(11);

    public bool IsT12 => caseIndex == 13;

    public T12 AsT12 => caseIndex == 13
        ? value12
        : throw InvalidCase(12);

    public bool IsT13 => caseIndex == 14;

    public T13 AsT13 => caseIndex == 14
        ? value13
        : throw InvalidCase(13);

    public bool IsT14 => caseIndex == 15;

    public T14 AsT14 => caseIndex == 15
        ? value14
        : throw InvalidCase(14);

    public bool IsT15 => caseIndex == 16;

    public T15 AsT15 => caseIndex == 16
        ? value15
        : throw InvalidCase(15);

    public bool IsT16 => caseIndex == 17;

    public T16 AsT16 => caseIndex == 17
        ? value16
        : throw InvalidCase(16);

    public bool IsT17 => caseIndex == 18;

    public T17 AsT17 => caseIndex == 18
        ? value17
        : throw InvalidCase(17);

    public bool IsT18 => caseIndex == 19;

    public T18 AsT18 => caseIndex == 19
        ? value18
        : throw InvalidCase(18);

    public bool IsT19 => caseIndex == 20;

    public T19 AsT19 => caseIndex == 20
        ? value19
        : throw InvalidCase(19);

    public bool IsT20 => caseIndex == 21;

    public T20 AsT20 => caseIndex == 21
        ? value20
        : throw InvalidCase(20);

    public bool IsT21 => caseIndex == 22;

    public T21 AsT21 => caseIndex == 22
        ? value21
        : throw InvalidCase(21);

    public bool IsT22 => caseIndex == 23;

    public T22 AsT22 => caseIndex == 23
        ? value22
        : throw InvalidCase(22);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22> FromT0(T0 value) =>
        new(1, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22> FromT1(T1 value) =>
        new(2, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22> FromT2(T2 value) =>
        new(3, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22> FromT3(T3 value) =>
        new(4, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22> FromT4(T4 value) =>
        new(5, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22> FromT5(T5 value) =>
        new(6, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22> FromT6(T6 value) =>
        new(7, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22> FromT7(T7 value) =>
        new(8, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22> FromT8(T8 value) =>
        new(9, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22> FromT9(T9 value) =>
        new(10, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22> FromT10(T10 value) =>
        new(11, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22> FromT11(T11 value) =>
        new(12, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22> FromT12(T12 value) =>
        new(13, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22> FromT13(T13 value) =>
        new(14, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22> FromT14(T14 value) =>
        new(15, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22> FromT15(T15 value) =>
        new(16, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22> FromT16(T16 value) =>
        new(17, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22> FromT17(T17 value) =>
        new(18, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22> FromT18(T18 value) =>
        new(19, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22> FromT19(T19 value) =>
        new(20, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22> FromT20(T20 value) =>
        new(21, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22> FromT21(T21 value) =>
        new(22, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22> FromT22(T22 value) =>
        new(23, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value);

    public TResult Match<TResult>(
        Func<T0, TResult> onT0,
        Func<T1, TResult> onT1,
        Func<T2, TResult> onT2,
        Func<T3, TResult> onT3,
        Func<T4, TResult> onT4,
        Func<T5, TResult> onT5,
        Func<T6, TResult> onT6,
        Func<T7, TResult> onT7,
        Func<T8, TResult> onT8,
        Func<T9, TResult> onT9,
        Func<T10, TResult> onT10,
        Func<T11, TResult> onT11,
        Func<T12, TResult> onT12,
        Func<T13, TResult> onT13,
        Func<T14, TResult> onT14,
        Func<T15, TResult> onT15,
        Func<T16, TResult> onT16,
        Func<T17, TResult> onT17,
        Func<T18, TResult> onT18,
        Func<T19, TResult> onT19,
        Func<T20, TResult> onT20,
        Func<T21, TResult> onT21,
        Func<T22, TResult> onT22)
    {
        ArgumentNullException.ThrowIfNull(onT0);
        ArgumentNullException.ThrowIfNull(onT1);
        ArgumentNullException.ThrowIfNull(onT2);
        ArgumentNullException.ThrowIfNull(onT3);
        ArgumentNullException.ThrowIfNull(onT4);
        ArgumentNullException.ThrowIfNull(onT5);
        ArgumentNullException.ThrowIfNull(onT6);
        ArgumentNullException.ThrowIfNull(onT7);
        ArgumentNullException.ThrowIfNull(onT8);
        ArgumentNullException.ThrowIfNull(onT9);
        ArgumentNullException.ThrowIfNull(onT10);
        ArgumentNullException.ThrowIfNull(onT11);
        ArgumentNullException.ThrowIfNull(onT12);
        ArgumentNullException.ThrowIfNull(onT13);
        ArgumentNullException.ThrowIfNull(onT14);
        ArgumentNullException.ThrowIfNull(onT15);
        ArgumentNullException.ThrowIfNull(onT16);
        ArgumentNullException.ThrowIfNull(onT17);
        ArgumentNullException.ThrowIfNull(onT18);
        ArgumentNullException.ThrowIfNull(onT19);
        ArgumentNullException.ThrowIfNull(onT20);
        ArgumentNullException.ThrowIfNull(onT21);
        ArgumentNullException.ThrowIfNull(onT22);
        return caseIndex switch
        {
            1 => onT0(value0),
            2 => onT1(value1),
            3 => onT2(value2),
            4 => onT3(value3),
            5 => onT4(value4),
            6 => onT5(value5),
            7 => onT6(value6),
            8 => onT7(value7),
            9 => onT8(value8),
            10 => onT9(value9),
            11 => onT10(value10),
            12 => onT11(value11),
            13 => onT12(value12),
            14 => onT13(value13),
            15 => onT14(value14),
            16 => onT15(value15),
            17 => onT16(value16),
            18 => onT17(value17),
            19 => onT18(value18),
            20 => onT19(value19),
            21 => onT20(value20),
            22 => onT21(value21),
            23 => onT22(value22),
            _ => throw InvalidCaseForOperation(),
        };
    }

    public void Switch(
        Action<T0> onT0,
        Action<T1> onT1,
        Action<T2> onT2,
        Action<T3> onT3,
        Action<T4> onT4,
        Action<T5> onT5,
        Action<T6> onT6,
        Action<T7> onT7,
        Action<T8> onT8,
        Action<T9> onT9,
        Action<T10> onT10,
        Action<T11> onT11,
        Action<T12> onT12,
        Action<T13> onT13,
        Action<T14> onT14,
        Action<T15> onT15,
        Action<T16> onT16,
        Action<T17> onT17,
        Action<T18> onT18,
        Action<T19> onT19,
        Action<T20> onT20,
        Action<T21> onT21,
        Action<T22> onT22)
    {
        ArgumentNullException.ThrowIfNull(onT0);
        ArgumentNullException.ThrowIfNull(onT1);
        ArgumentNullException.ThrowIfNull(onT2);
        ArgumentNullException.ThrowIfNull(onT3);
        ArgumentNullException.ThrowIfNull(onT4);
        ArgumentNullException.ThrowIfNull(onT5);
        ArgumentNullException.ThrowIfNull(onT6);
        ArgumentNullException.ThrowIfNull(onT7);
        ArgumentNullException.ThrowIfNull(onT8);
        ArgumentNullException.ThrowIfNull(onT9);
        ArgumentNullException.ThrowIfNull(onT10);
        ArgumentNullException.ThrowIfNull(onT11);
        ArgumentNullException.ThrowIfNull(onT12);
        ArgumentNullException.ThrowIfNull(onT13);
        ArgumentNullException.ThrowIfNull(onT14);
        ArgumentNullException.ThrowIfNull(onT15);
        ArgumentNullException.ThrowIfNull(onT16);
        ArgumentNullException.ThrowIfNull(onT17);
        ArgumentNullException.ThrowIfNull(onT18);
        ArgumentNullException.ThrowIfNull(onT19);
        ArgumentNullException.ThrowIfNull(onT20);
        ArgumentNullException.ThrowIfNull(onT21);
        ArgumentNullException.ThrowIfNull(onT22);
        switch (caseIndex)
        {
            case 1:
                onT0(value0);
                return;
            case 2:
                onT1(value1);
                return;
            case 3:
                onT2(value2);
                return;
            case 4:
                onT3(value3);
                return;
            case 5:
                onT4(value4);
                return;
            case 6:
                onT5(value5);
                return;
            case 7:
                onT6(value6);
                return;
            case 8:
                onT7(value7);
                return;
            case 9:
                onT8(value8);
                return;
            case 10:
                onT9(value9);
                return;
            case 11:
                onT10(value10);
                return;
            case 12:
                onT11(value11);
                return;
            case 13:
                onT12(value12);
                return;
            case 14:
                onT13(value13);
                return;
            case 15:
                onT14(value14);
                return;
            case 16:
                onT15(value15);
                return;
            case 17:
                onT16(value16);
                return;
            case 18:
                onT17(value17);
                return;
            case 19:
                onT18(value18);
                return;
            case 20:
                onT19(value19);
                return;
            case 21:
                onT20(value20);
                return;
            case 22:
                onT21(value21);
                return;
            case 23:
                onT22(value22);
                return;
            default:
                throw InvalidCaseForOperation();
        }
    }

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22>(T0 value) =>
        FromT0(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22>(T1 value) =>
        FromT1(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22>(T2 value) =>
        FromT2(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22>(T3 value) =>
        FromT3(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22>(T4 value) =>
        FromT4(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22>(T5 value) =>
        FromT5(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22>(T6 value) =>
        FromT6(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22>(T7 value) =>
        FromT7(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22>(T8 value) =>
        FromT8(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22>(T9 value) =>
        FromT9(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22>(T10 value) =>
        FromT10(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22>(T11 value) =>
        FromT11(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22>(T12 value) =>
        FromT12(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22>(T13 value) =>
        FromT13(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22>(T14 value) =>
        FromT14(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22>(T15 value) =>
        FromT15(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22>(T16 value) =>
        FromT16(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22>(T17 value) =>
        FromT17(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22>(T18 value) =>
        FromT18(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22>(T19 value) =>
        FromT19(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22>(T20 value) =>
        FromT20(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22>(T21 value) =>
        FromT21(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22>(T22 value) =>
        FromT22(value);

    public bool Equals(BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22> other) =>
        caseIndex == other.caseIndex
        && caseIndex switch
        {
            0 => true,
            1 => EqualityComparer<T0>.Default.Equals(value0, other.value0),
            2 => EqualityComparer<T1>.Default.Equals(value1, other.value1),
            3 => EqualityComparer<T2>.Default.Equals(value2, other.value2),
            4 => EqualityComparer<T3>.Default.Equals(value3, other.value3),
            5 => EqualityComparer<T4>.Default.Equals(value4, other.value4),
            6 => EqualityComparer<T5>.Default.Equals(value5, other.value5),
            7 => EqualityComparer<T6>.Default.Equals(value6, other.value6),
            8 => EqualityComparer<T7>.Default.Equals(value7, other.value7),
            9 => EqualityComparer<T8>.Default.Equals(value8, other.value8),
            10 => EqualityComparer<T9>.Default.Equals(value9, other.value9),
            11 => EqualityComparer<T10>.Default.Equals(value10, other.value10),
            12 => EqualityComparer<T11>.Default.Equals(value11, other.value11),
            13 => EqualityComparer<T12>.Default.Equals(value12, other.value12),
            14 => EqualityComparer<T13>.Default.Equals(value13, other.value13),
            15 => EqualityComparer<T14>.Default.Equals(value14, other.value14),
            16 => EqualityComparer<T15>.Default.Equals(value15, other.value15),
            17 => EqualityComparer<T16>.Default.Equals(value16, other.value16),
            18 => EqualityComparer<T17>.Default.Equals(value17, other.value17),
            19 => EqualityComparer<T18>.Default.Equals(value18, other.value18),
            20 => EqualityComparer<T19>.Default.Equals(value19, other.value19),
            21 => EqualityComparer<T20>.Default.Equals(value20, other.value20),
            22 => EqualityComparer<T21>.Default.Equals(value21, other.value21),
            23 => EqualityComparer<T22>.Default.Equals(value22, other.value22),
            _ => false,
        };

    public override bool Equals(object? obj) =>
        obj is BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22> other && Equals(other);

    public override int GetHashCode() =>
        caseIndex switch
        {
            0 => 0,
            1 => HashCode.Combine(1, EqualityComparer<T0>.Default.GetHashCode(value0!)),
            2 => HashCode.Combine(2, EqualityComparer<T1>.Default.GetHashCode(value1!)),
            3 => HashCode.Combine(3, EqualityComparer<T2>.Default.GetHashCode(value2!)),
            4 => HashCode.Combine(4, EqualityComparer<T3>.Default.GetHashCode(value3!)),
            5 => HashCode.Combine(5, EqualityComparer<T4>.Default.GetHashCode(value4!)),
            6 => HashCode.Combine(6, EqualityComparer<T5>.Default.GetHashCode(value5!)),
            7 => HashCode.Combine(7, EqualityComparer<T6>.Default.GetHashCode(value6!)),
            8 => HashCode.Combine(8, EqualityComparer<T7>.Default.GetHashCode(value7!)),
            9 => HashCode.Combine(9, EqualityComparer<T8>.Default.GetHashCode(value8!)),
            10 => HashCode.Combine(10, EqualityComparer<T9>.Default.GetHashCode(value9!)),
            11 => HashCode.Combine(11, EqualityComparer<T10>.Default.GetHashCode(value10!)),
            12 => HashCode.Combine(12, EqualityComparer<T11>.Default.GetHashCode(value11!)),
            13 => HashCode.Combine(13, EqualityComparer<T12>.Default.GetHashCode(value12!)),
            14 => HashCode.Combine(14, EqualityComparer<T13>.Default.GetHashCode(value13!)),
            15 => HashCode.Combine(15, EqualityComparer<T14>.Default.GetHashCode(value14!)),
            16 => HashCode.Combine(16, EqualityComparer<T15>.Default.GetHashCode(value15!)),
            17 => HashCode.Combine(17, EqualityComparer<T16>.Default.GetHashCode(value16!)),
            18 => HashCode.Combine(18, EqualityComparer<T17>.Default.GetHashCode(value17!)),
            19 => HashCode.Combine(19, EqualityComparer<T18>.Default.GetHashCode(value18!)),
            20 => HashCode.Combine(20, EqualityComparer<T19>.Default.GetHashCode(value19!)),
            21 => HashCode.Combine(21, EqualityComparer<T20>.Default.GetHashCode(value20!)),
            22 => HashCode.Combine(22, EqualityComparer<T21>.Default.GetHashCode(value21!)),
            23 => HashCode.Combine(23, EqualityComparer<T22>.Default.GetHashCode(value22!)),
            _ => 0,
        };

    public static bool operator ==(BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22> left, BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22> right) =>
        left.Equals(right);

    public static bool operator !=(BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22> left, BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22> right) =>
        !left.Equals(right);

    internal int ActiveCaseForCodec => caseIndex switch
    {
        1 => 0,
        2 => 1,
        3 => 2,
        4 => 3,
        5 => 4,
        6 => 5,
        7 => 6,
        8 => 7,
        9 => 8,
        10 => 9,
        11 => 10,
        12 => 11,
        13 => 12,
        14 => 13,
        15 => 14,
        16 => 15,
        17 => 16,
        18 => 17,
        19 => 18,
        20 => 19,
        21 => 20,
        22 => 21,
        23 => 22,
        _ => throw InvalidCaseForOperation(),
    };

    internal object? ValueForCodec => caseIndex switch
    {
        1 => value0,
        2 => value1,
        3 => value2,
        4 => value3,
        5 => value4,
        6 => value5,
        7 => value6,
        8 => value7,
        9 => value8,
        10 => value9,
        11 => value10,
        12 => value11,
        13 => value12,
        14 => value13,
        15 => value14,
        16 => value15,
        17 => value16,
        18 => value17,
        19 => value18,
        20 => value19,
        21 => value20,
        22 => value21,
        23 => value22,
        _ => throw InvalidCaseForOperation(),
    };

    private InvalidOperationException InvalidCase(int requested) =>
        new(
            caseIndex == 0
                ? "The BAML union is uninitialized."
                : $"The BAML union does not contain T{requested}.");

    private InvalidOperationException InvalidCaseForOperation() =>
        new("The BAML union is uninitialized.");
}

public readonly struct BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23> : IEquatable<BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23>>
{
    private readonly byte caseIndex;
    private readonly T0 value0;
    private readonly T1 value1;
    private readonly T2 value2;
    private readonly T3 value3;
    private readonly T4 value4;
    private readonly T5 value5;
    private readonly T6 value6;
    private readonly T7 value7;
    private readonly T8 value8;
    private readonly T9 value9;
    private readonly T10 value10;
    private readonly T11 value11;
    private readonly T12 value12;
    private readonly T13 value13;
    private readonly T14 value14;
    private readonly T15 value15;
    private readonly T16 value16;
    private readonly T17 value17;
    private readonly T18 value18;
    private readonly T19 value19;
    private readonly T20 value20;
    private readonly T21 value21;
    private readonly T22 value22;
    private readonly T23 value23;

    private BamlUnion(byte caseIndex, T0 value0, T1 value1, T2 value2, T3 value3, T4 value4, T5 value5, T6 value6, T7 value7, T8 value8, T9 value9, T10 value10, T11 value11, T12 value12, T13 value13, T14 value14, T15 value15, T16 value16, T17 value17, T18 value18, T19 value19, T20 value20, T21 value21, T22 value22, T23 value23)
    {
        this.caseIndex = caseIndex;
        this.value0 = value0;
        this.value1 = value1;
        this.value2 = value2;
        this.value3 = value3;
        this.value4 = value4;
        this.value5 = value5;
        this.value6 = value6;
        this.value7 = value7;
        this.value8 = value8;
        this.value9 = value9;
        this.value10 = value10;
        this.value11 = value11;
        this.value12 = value12;
        this.value13 = value13;
        this.value14 = value14;
        this.value15 = value15;
        this.value16 = value16;
        this.value17 = value17;
        this.value18 = value18;
        this.value19 = value19;
        this.value20 = value20;
        this.value21 = value21;
        this.value22 = value22;
        this.value23 = value23;
    }

    public bool IsT0 => caseIndex == 1;

    public T0 AsT0 => caseIndex == 1
        ? value0
        : throw InvalidCase(0);

    public bool IsT1 => caseIndex == 2;

    public T1 AsT1 => caseIndex == 2
        ? value1
        : throw InvalidCase(1);

    public bool IsT2 => caseIndex == 3;

    public T2 AsT2 => caseIndex == 3
        ? value2
        : throw InvalidCase(2);

    public bool IsT3 => caseIndex == 4;

    public T3 AsT3 => caseIndex == 4
        ? value3
        : throw InvalidCase(3);

    public bool IsT4 => caseIndex == 5;

    public T4 AsT4 => caseIndex == 5
        ? value4
        : throw InvalidCase(4);

    public bool IsT5 => caseIndex == 6;

    public T5 AsT5 => caseIndex == 6
        ? value5
        : throw InvalidCase(5);

    public bool IsT6 => caseIndex == 7;

    public T6 AsT6 => caseIndex == 7
        ? value6
        : throw InvalidCase(6);

    public bool IsT7 => caseIndex == 8;

    public T7 AsT7 => caseIndex == 8
        ? value7
        : throw InvalidCase(7);

    public bool IsT8 => caseIndex == 9;

    public T8 AsT8 => caseIndex == 9
        ? value8
        : throw InvalidCase(8);

    public bool IsT9 => caseIndex == 10;

    public T9 AsT9 => caseIndex == 10
        ? value9
        : throw InvalidCase(9);

    public bool IsT10 => caseIndex == 11;

    public T10 AsT10 => caseIndex == 11
        ? value10
        : throw InvalidCase(10);

    public bool IsT11 => caseIndex == 12;

    public T11 AsT11 => caseIndex == 12
        ? value11
        : throw InvalidCase(11);

    public bool IsT12 => caseIndex == 13;

    public T12 AsT12 => caseIndex == 13
        ? value12
        : throw InvalidCase(12);

    public bool IsT13 => caseIndex == 14;

    public T13 AsT13 => caseIndex == 14
        ? value13
        : throw InvalidCase(13);

    public bool IsT14 => caseIndex == 15;

    public T14 AsT14 => caseIndex == 15
        ? value14
        : throw InvalidCase(14);

    public bool IsT15 => caseIndex == 16;

    public T15 AsT15 => caseIndex == 16
        ? value15
        : throw InvalidCase(15);

    public bool IsT16 => caseIndex == 17;

    public T16 AsT16 => caseIndex == 17
        ? value16
        : throw InvalidCase(16);

    public bool IsT17 => caseIndex == 18;

    public T17 AsT17 => caseIndex == 18
        ? value17
        : throw InvalidCase(17);

    public bool IsT18 => caseIndex == 19;

    public T18 AsT18 => caseIndex == 19
        ? value18
        : throw InvalidCase(18);

    public bool IsT19 => caseIndex == 20;

    public T19 AsT19 => caseIndex == 20
        ? value19
        : throw InvalidCase(19);

    public bool IsT20 => caseIndex == 21;

    public T20 AsT20 => caseIndex == 21
        ? value20
        : throw InvalidCase(20);

    public bool IsT21 => caseIndex == 22;

    public T21 AsT21 => caseIndex == 22
        ? value21
        : throw InvalidCase(21);

    public bool IsT22 => caseIndex == 23;

    public T22 AsT22 => caseIndex == 23
        ? value22
        : throw InvalidCase(22);

    public bool IsT23 => caseIndex == 24;

    public T23 AsT23 => caseIndex == 24
        ? value23
        : throw InvalidCase(23);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23> FromT0(T0 value) =>
        new(1, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23> FromT1(T1 value) =>
        new(2, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23> FromT2(T2 value) =>
        new(3, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23> FromT3(T3 value) =>
        new(4, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23> FromT4(T4 value) =>
        new(5, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23> FromT5(T5 value) =>
        new(6, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23> FromT6(T6 value) =>
        new(7, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23> FromT7(T7 value) =>
        new(8, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23> FromT8(T8 value) =>
        new(9, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23> FromT9(T9 value) =>
        new(10, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23> FromT10(T10 value) =>
        new(11, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23> FromT11(T11 value) =>
        new(12, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23> FromT12(T12 value) =>
        new(13, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23> FromT13(T13 value) =>
        new(14, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23> FromT14(T14 value) =>
        new(15, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23> FromT15(T15 value) =>
        new(16, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23> FromT16(T16 value) =>
        new(17, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23> FromT17(T17 value) =>
        new(18, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23> FromT18(T18 value) =>
        new(19, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23> FromT19(T19 value) =>
        new(20, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23> FromT20(T20 value) =>
        new(21, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23> FromT21(T21 value) =>
        new(22, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23> FromT22(T22 value) =>
        new(23, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23> FromT23(T23 value) =>
        new(24, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value);

    public TResult Match<TResult>(
        Func<T0, TResult> onT0,
        Func<T1, TResult> onT1,
        Func<T2, TResult> onT2,
        Func<T3, TResult> onT3,
        Func<T4, TResult> onT4,
        Func<T5, TResult> onT5,
        Func<T6, TResult> onT6,
        Func<T7, TResult> onT7,
        Func<T8, TResult> onT8,
        Func<T9, TResult> onT9,
        Func<T10, TResult> onT10,
        Func<T11, TResult> onT11,
        Func<T12, TResult> onT12,
        Func<T13, TResult> onT13,
        Func<T14, TResult> onT14,
        Func<T15, TResult> onT15,
        Func<T16, TResult> onT16,
        Func<T17, TResult> onT17,
        Func<T18, TResult> onT18,
        Func<T19, TResult> onT19,
        Func<T20, TResult> onT20,
        Func<T21, TResult> onT21,
        Func<T22, TResult> onT22,
        Func<T23, TResult> onT23)
    {
        ArgumentNullException.ThrowIfNull(onT0);
        ArgumentNullException.ThrowIfNull(onT1);
        ArgumentNullException.ThrowIfNull(onT2);
        ArgumentNullException.ThrowIfNull(onT3);
        ArgumentNullException.ThrowIfNull(onT4);
        ArgumentNullException.ThrowIfNull(onT5);
        ArgumentNullException.ThrowIfNull(onT6);
        ArgumentNullException.ThrowIfNull(onT7);
        ArgumentNullException.ThrowIfNull(onT8);
        ArgumentNullException.ThrowIfNull(onT9);
        ArgumentNullException.ThrowIfNull(onT10);
        ArgumentNullException.ThrowIfNull(onT11);
        ArgumentNullException.ThrowIfNull(onT12);
        ArgumentNullException.ThrowIfNull(onT13);
        ArgumentNullException.ThrowIfNull(onT14);
        ArgumentNullException.ThrowIfNull(onT15);
        ArgumentNullException.ThrowIfNull(onT16);
        ArgumentNullException.ThrowIfNull(onT17);
        ArgumentNullException.ThrowIfNull(onT18);
        ArgumentNullException.ThrowIfNull(onT19);
        ArgumentNullException.ThrowIfNull(onT20);
        ArgumentNullException.ThrowIfNull(onT21);
        ArgumentNullException.ThrowIfNull(onT22);
        ArgumentNullException.ThrowIfNull(onT23);
        return caseIndex switch
        {
            1 => onT0(value0),
            2 => onT1(value1),
            3 => onT2(value2),
            4 => onT3(value3),
            5 => onT4(value4),
            6 => onT5(value5),
            7 => onT6(value6),
            8 => onT7(value7),
            9 => onT8(value8),
            10 => onT9(value9),
            11 => onT10(value10),
            12 => onT11(value11),
            13 => onT12(value12),
            14 => onT13(value13),
            15 => onT14(value14),
            16 => onT15(value15),
            17 => onT16(value16),
            18 => onT17(value17),
            19 => onT18(value18),
            20 => onT19(value19),
            21 => onT20(value20),
            22 => onT21(value21),
            23 => onT22(value22),
            24 => onT23(value23),
            _ => throw InvalidCaseForOperation(),
        };
    }

    public void Switch(
        Action<T0> onT0,
        Action<T1> onT1,
        Action<T2> onT2,
        Action<T3> onT3,
        Action<T4> onT4,
        Action<T5> onT5,
        Action<T6> onT6,
        Action<T7> onT7,
        Action<T8> onT8,
        Action<T9> onT9,
        Action<T10> onT10,
        Action<T11> onT11,
        Action<T12> onT12,
        Action<T13> onT13,
        Action<T14> onT14,
        Action<T15> onT15,
        Action<T16> onT16,
        Action<T17> onT17,
        Action<T18> onT18,
        Action<T19> onT19,
        Action<T20> onT20,
        Action<T21> onT21,
        Action<T22> onT22,
        Action<T23> onT23)
    {
        ArgumentNullException.ThrowIfNull(onT0);
        ArgumentNullException.ThrowIfNull(onT1);
        ArgumentNullException.ThrowIfNull(onT2);
        ArgumentNullException.ThrowIfNull(onT3);
        ArgumentNullException.ThrowIfNull(onT4);
        ArgumentNullException.ThrowIfNull(onT5);
        ArgumentNullException.ThrowIfNull(onT6);
        ArgumentNullException.ThrowIfNull(onT7);
        ArgumentNullException.ThrowIfNull(onT8);
        ArgumentNullException.ThrowIfNull(onT9);
        ArgumentNullException.ThrowIfNull(onT10);
        ArgumentNullException.ThrowIfNull(onT11);
        ArgumentNullException.ThrowIfNull(onT12);
        ArgumentNullException.ThrowIfNull(onT13);
        ArgumentNullException.ThrowIfNull(onT14);
        ArgumentNullException.ThrowIfNull(onT15);
        ArgumentNullException.ThrowIfNull(onT16);
        ArgumentNullException.ThrowIfNull(onT17);
        ArgumentNullException.ThrowIfNull(onT18);
        ArgumentNullException.ThrowIfNull(onT19);
        ArgumentNullException.ThrowIfNull(onT20);
        ArgumentNullException.ThrowIfNull(onT21);
        ArgumentNullException.ThrowIfNull(onT22);
        ArgumentNullException.ThrowIfNull(onT23);
        switch (caseIndex)
        {
            case 1:
                onT0(value0);
                return;
            case 2:
                onT1(value1);
                return;
            case 3:
                onT2(value2);
                return;
            case 4:
                onT3(value3);
                return;
            case 5:
                onT4(value4);
                return;
            case 6:
                onT5(value5);
                return;
            case 7:
                onT6(value6);
                return;
            case 8:
                onT7(value7);
                return;
            case 9:
                onT8(value8);
                return;
            case 10:
                onT9(value9);
                return;
            case 11:
                onT10(value10);
                return;
            case 12:
                onT11(value11);
                return;
            case 13:
                onT12(value12);
                return;
            case 14:
                onT13(value13);
                return;
            case 15:
                onT14(value14);
                return;
            case 16:
                onT15(value15);
                return;
            case 17:
                onT16(value16);
                return;
            case 18:
                onT17(value17);
                return;
            case 19:
                onT18(value18);
                return;
            case 20:
                onT19(value19);
                return;
            case 21:
                onT20(value20);
                return;
            case 22:
                onT21(value21);
                return;
            case 23:
                onT22(value22);
                return;
            case 24:
                onT23(value23);
                return;
            default:
                throw InvalidCaseForOperation();
        }
    }

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23>(T0 value) =>
        FromT0(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23>(T1 value) =>
        FromT1(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23>(T2 value) =>
        FromT2(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23>(T3 value) =>
        FromT3(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23>(T4 value) =>
        FromT4(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23>(T5 value) =>
        FromT5(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23>(T6 value) =>
        FromT6(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23>(T7 value) =>
        FromT7(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23>(T8 value) =>
        FromT8(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23>(T9 value) =>
        FromT9(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23>(T10 value) =>
        FromT10(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23>(T11 value) =>
        FromT11(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23>(T12 value) =>
        FromT12(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23>(T13 value) =>
        FromT13(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23>(T14 value) =>
        FromT14(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23>(T15 value) =>
        FromT15(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23>(T16 value) =>
        FromT16(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23>(T17 value) =>
        FromT17(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23>(T18 value) =>
        FromT18(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23>(T19 value) =>
        FromT19(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23>(T20 value) =>
        FromT20(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23>(T21 value) =>
        FromT21(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23>(T22 value) =>
        FromT22(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23>(T23 value) =>
        FromT23(value);

    public bool Equals(BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23> other) =>
        caseIndex == other.caseIndex
        && caseIndex switch
        {
            0 => true,
            1 => EqualityComparer<T0>.Default.Equals(value0, other.value0),
            2 => EqualityComparer<T1>.Default.Equals(value1, other.value1),
            3 => EqualityComparer<T2>.Default.Equals(value2, other.value2),
            4 => EqualityComparer<T3>.Default.Equals(value3, other.value3),
            5 => EqualityComparer<T4>.Default.Equals(value4, other.value4),
            6 => EqualityComparer<T5>.Default.Equals(value5, other.value5),
            7 => EqualityComparer<T6>.Default.Equals(value6, other.value6),
            8 => EqualityComparer<T7>.Default.Equals(value7, other.value7),
            9 => EqualityComparer<T8>.Default.Equals(value8, other.value8),
            10 => EqualityComparer<T9>.Default.Equals(value9, other.value9),
            11 => EqualityComparer<T10>.Default.Equals(value10, other.value10),
            12 => EqualityComparer<T11>.Default.Equals(value11, other.value11),
            13 => EqualityComparer<T12>.Default.Equals(value12, other.value12),
            14 => EqualityComparer<T13>.Default.Equals(value13, other.value13),
            15 => EqualityComparer<T14>.Default.Equals(value14, other.value14),
            16 => EqualityComparer<T15>.Default.Equals(value15, other.value15),
            17 => EqualityComparer<T16>.Default.Equals(value16, other.value16),
            18 => EqualityComparer<T17>.Default.Equals(value17, other.value17),
            19 => EqualityComparer<T18>.Default.Equals(value18, other.value18),
            20 => EqualityComparer<T19>.Default.Equals(value19, other.value19),
            21 => EqualityComparer<T20>.Default.Equals(value20, other.value20),
            22 => EqualityComparer<T21>.Default.Equals(value21, other.value21),
            23 => EqualityComparer<T22>.Default.Equals(value22, other.value22),
            24 => EqualityComparer<T23>.Default.Equals(value23, other.value23),
            _ => false,
        };

    public override bool Equals(object? obj) =>
        obj is BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23> other && Equals(other);

    public override int GetHashCode() =>
        caseIndex switch
        {
            0 => 0,
            1 => HashCode.Combine(1, EqualityComparer<T0>.Default.GetHashCode(value0!)),
            2 => HashCode.Combine(2, EqualityComparer<T1>.Default.GetHashCode(value1!)),
            3 => HashCode.Combine(3, EqualityComparer<T2>.Default.GetHashCode(value2!)),
            4 => HashCode.Combine(4, EqualityComparer<T3>.Default.GetHashCode(value3!)),
            5 => HashCode.Combine(5, EqualityComparer<T4>.Default.GetHashCode(value4!)),
            6 => HashCode.Combine(6, EqualityComparer<T5>.Default.GetHashCode(value5!)),
            7 => HashCode.Combine(7, EqualityComparer<T6>.Default.GetHashCode(value6!)),
            8 => HashCode.Combine(8, EqualityComparer<T7>.Default.GetHashCode(value7!)),
            9 => HashCode.Combine(9, EqualityComparer<T8>.Default.GetHashCode(value8!)),
            10 => HashCode.Combine(10, EqualityComparer<T9>.Default.GetHashCode(value9!)),
            11 => HashCode.Combine(11, EqualityComparer<T10>.Default.GetHashCode(value10!)),
            12 => HashCode.Combine(12, EqualityComparer<T11>.Default.GetHashCode(value11!)),
            13 => HashCode.Combine(13, EqualityComparer<T12>.Default.GetHashCode(value12!)),
            14 => HashCode.Combine(14, EqualityComparer<T13>.Default.GetHashCode(value13!)),
            15 => HashCode.Combine(15, EqualityComparer<T14>.Default.GetHashCode(value14!)),
            16 => HashCode.Combine(16, EqualityComparer<T15>.Default.GetHashCode(value15!)),
            17 => HashCode.Combine(17, EqualityComparer<T16>.Default.GetHashCode(value16!)),
            18 => HashCode.Combine(18, EqualityComparer<T17>.Default.GetHashCode(value17!)),
            19 => HashCode.Combine(19, EqualityComparer<T18>.Default.GetHashCode(value18!)),
            20 => HashCode.Combine(20, EqualityComparer<T19>.Default.GetHashCode(value19!)),
            21 => HashCode.Combine(21, EqualityComparer<T20>.Default.GetHashCode(value20!)),
            22 => HashCode.Combine(22, EqualityComparer<T21>.Default.GetHashCode(value21!)),
            23 => HashCode.Combine(23, EqualityComparer<T22>.Default.GetHashCode(value22!)),
            24 => HashCode.Combine(24, EqualityComparer<T23>.Default.GetHashCode(value23!)),
            _ => 0,
        };

    public static bool operator ==(BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23> left, BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23> right) =>
        left.Equals(right);

    public static bool operator !=(BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23> left, BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23> right) =>
        !left.Equals(right);

    internal int ActiveCaseForCodec => caseIndex switch
    {
        1 => 0,
        2 => 1,
        3 => 2,
        4 => 3,
        5 => 4,
        6 => 5,
        7 => 6,
        8 => 7,
        9 => 8,
        10 => 9,
        11 => 10,
        12 => 11,
        13 => 12,
        14 => 13,
        15 => 14,
        16 => 15,
        17 => 16,
        18 => 17,
        19 => 18,
        20 => 19,
        21 => 20,
        22 => 21,
        23 => 22,
        24 => 23,
        _ => throw InvalidCaseForOperation(),
    };

    internal object? ValueForCodec => caseIndex switch
    {
        1 => value0,
        2 => value1,
        3 => value2,
        4 => value3,
        5 => value4,
        6 => value5,
        7 => value6,
        8 => value7,
        9 => value8,
        10 => value9,
        11 => value10,
        12 => value11,
        13 => value12,
        14 => value13,
        15 => value14,
        16 => value15,
        17 => value16,
        18 => value17,
        19 => value18,
        20 => value19,
        21 => value20,
        22 => value21,
        23 => value22,
        24 => value23,
        _ => throw InvalidCaseForOperation(),
    };

    private InvalidOperationException InvalidCase(int requested) =>
        new(
            caseIndex == 0
                ? "The BAML union is uninitialized."
                : $"The BAML union does not contain T{requested}.");

    private InvalidOperationException InvalidCaseForOperation() =>
        new("The BAML union is uninitialized.");
}

public readonly struct BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24> : IEquatable<BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24>>
{
    private readonly byte caseIndex;
    private readonly T0 value0;
    private readonly T1 value1;
    private readonly T2 value2;
    private readonly T3 value3;
    private readonly T4 value4;
    private readonly T5 value5;
    private readonly T6 value6;
    private readonly T7 value7;
    private readonly T8 value8;
    private readonly T9 value9;
    private readonly T10 value10;
    private readonly T11 value11;
    private readonly T12 value12;
    private readonly T13 value13;
    private readonly T14 value14;
    private readonly T15 value15;
    private readonly T16 value16;
    private readonly T17 value17;
    private readonly T18 value18;
    private readonly T19 value19;
    private readonly T20 value20;
    private readonly T21 value21;
    private readonly T22 value22;
    private readonly T23 value23;
    private readonly T24 value24;

    private BamlUnion(byte caseIndex, T0 value0, T1 value1, T2 value2, T3 value3, T4 value4, T5 value5, T6 value6, T7 value7, T8 value8, T9 value9, T10 value10, T11 value11, T12 value12, T13 value13, T14 value14, T15 value15, T16 value16, T17 value17, T18 value18, T19 value19, T20 value20, T21 value21, T22 value22, T23 value23, T24 value24)
    {
        this.caseIndex = caseIndex;
        this.value0 = value0;
        this.value1 = value1;
        this.value2 = value2;
        this.value3 = value3;
        this.value4 = value4;
        this.value5 = value5;
        this.value6 = value6;
        this.value7 = value7;
        this.value8 = value8;
        this.value9 = value9;
        this.value10 = value10;
        this.value11 = value11;
        this.value12 = value12;
        this.value13 = value13;
        this.value14 = value14;
        this.value15 = value15;
        this.value16 = value16;
        this.value17 = value17;
        this.value18 = value18;
        this.value19 = value19;
        this.value20 = value20;
        this.value21 = value21;
        this.value22 = value22;
        this.value23 = value23;
        this.value24 = value24;
    }

    public bool IsT0 => caseIndex == 1;

    public T0 AsT0 => caseIndex == 1
        ? value0
        : throw InvalidCase(0);

    public bool IsT1 => caseIndex == 2;

    public T1 AsT1 => caseIndex == 2
        ? value1
        : throw InvalidCase(1);

    public bool IsT2 => caseIndex == 3;

    public T2 AsT2 => caseIndex == 3
        ? value2
        : throw InvalidCase(2);

    public bool IsT3 => caseIndex == 4;

    public T3 AsT3 => caseIndex == 4
        ? value3
        : throw InvalidCase(3);

    public bool IsT4 => caseIndex == 5;

    public T4 AsT4 => caseIndex == 5
        ? value4
        : throw InvalidCase(4);

    public bool IsT5 => caseIndex == 6;

    public T5 AsT5 => caseIndex == 6
        ? value5
        : throw InvalidCase(5);

    public bool IsT6 => caseIndex == 7;

    public T6 AsT6 => caseIndex == 7
        ? value6
        : throw InvalidCase(6);

    public bool IsT7 => caseIndex == 8;

    public T7 AsT7 => caseIndex == 8
        ? value7
        : throw InvalidCase(7);

    public bool IsT8 => caseIndex == 9;

    public T8 AsT8 => caseIndex == 9
        ? value8
        : throw InvalidCase(8);

    public bool IsT9 => caseIndex == 10;

    public T9 AsT9 => caseIndex == 10
        ? value9
        : throw InvalidCase(9);

    public bool IsT10 => caseIndex == 11;

    public T10 AsT10 => caseIndex == 11
        ? value10
        : throw InvalidCase(10);

    public bool IsT11 => caseIndex == 12;

    public T11 AsT11 => caseIndex == 12
        ? value11
        : throw InvalidCase(11);

    public bool IsT12 => caseIndex == 13;

    public T12 AsT12 => caseIndex == 13
        ? value12
        : throw InvalidCase(12);

    public bool IsT13 => caseIndex == 14;

    public T13 AsT13 => caseIndex == 14
        ? value13
        : throw InvalidCase(13);

    public bool IsT14 => caseIndex == 15;

    public T14 AsT14 => caseIndex == 15
        ? value14
        : throw InvalidCase(14);

    public bool IsT15 => caseIndex == 16;

    public T15 AsT15 => caseIndex == 16
        ? value15
        : throw InvalidCase(15);

    public bool IsT16 => caseIndex == 17;

    public T16 AsT16 => caseIndex == 17
        ? value16
        : throw InvalidCase(16);

    public bool IsT17 => caseIndex == 18;

    public T17 AsT17 => caseIndex == 18
        ? value17
        : throw InvalidCase(17);

    public bool IsT18 => caseIndex == 19;

    public T18 AsT18 => caseIndex == 19
        ? value18
        : throw InvalidCase(18);

    public bool IsT19 => caseIndex == 20;

    public T19 AsT19 => caseIndex == 20
        ? value19
        : throw InvalidCase(19);

    public bool IsT20 => caseIndex == 21;

    public T20 AsT20 => caseIndex == 21
        ? value20
        : throw InvalidCase(20);

    public bool IsT21 => caseIndex == 22;

    public T21 AsT21 => caseIndex == 22
        ? value21
        : throw InvalidCase(21);

    public bool IsT22 => caseIndex == 23;

    public T22 AsT22 => caseIndex == 23
        ? value22
        : throw InvalidCase(22);

    public bool IsT23 => caseIndex == 24;

    public T23 AsT23 => caseIndex == 24
        ? value23
        : throw InvalidCase(23);

    public bool IsT24 => caseIndex == 25;

    public T24 AsT24 => caseIndex == 25
        ? value24
        : throw InvalidCase(24);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24> FromT0(T0 value) =>
        new(1, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24> FromT1(T1 value) =>
        new(2, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24> FromT2(T2 value) =>
        new(3, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24> FromT3(T3 value) =>
        new(4, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24> FromT4(T4 value) =>
        new(5, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24> FromT5(T5 value) =>
        new(6, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24> FromT6(T6 value) =>
        new(7, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24> FromT7(T7 value) =>
        new(8, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24> FromT8(T8 value) =>
        new(9, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24> FromT9(T9 value) =>
        new(10, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24> FromT10(T10 value) =>
        new(11, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24> FromT11(T11 value) =>
        new(12, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24> FromT12(T12 value) =>
        new(13, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24> FromT13(T13 value) =>
        new(14, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24> FromT14(T14 value) =>
        new(15, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24> FromT15(T15 value) =>
        new(16, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24> FromT16(T16 value) =>
        new(17, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24> FromT17(T17 value) =>
        new(18, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24> FromT18(T18 value) =>
        new(19, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24> FromT19(T19 value) =>
        new(20, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24> FromT20(T20 value) =>
        new(21, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24> FromT21(T21 value) =>
        new(22, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24> FromT22(T22 value) =>
        new(23, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24> FromT23(T23 value) =>
        new(24, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24> FromT24(T24 value) =>
        new(25, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value);

    public TResult Match<TResult>(
        Func<T0, TResult> onT0,
        Func<T1, TResult> onT1,
        Func<T2, TResult> onT2,
        Func<T3, TResult> onT3,
        Func<T4, TResult> onT4,
        Func<T5, TResult> onT5,
        Func<T6, TResult> onT6,
        Func<T7, TResult> onT7,
        Func<T8, TResult> onT8,
        Func<T9, TResult> onT9,
        Func<T10, TResult> onT10,
        Func<T11, TResult> onT11,
        Func<T12, TResult> onT12,
        Func<T13, TResult> onT13,
        Func<T14, TResult> onT14,
        Func<T15, TResult> onT15,
        Func<T16, TResult> onT16,
        Func<T17, TResult> onT17,
        Func<T18, TResult> onT18,
        Func<T19, TResult> onT19,
        Func<T20, TResult> onT20,
        Func<T21, TResult> onT21,
        Func<T22, TResult> onT22,
        Func<T23, TResult> onT23,
        Func<T24, TResult> onT24)
    {
        ArgumentNullException.ThrowIfNull(onT0);
        ArgumentNullException.ThrowIfNull(onT1);
        ArgumentNullException.ThrowIfNull(onT2);
        ArgumentNullException.ThrowIfNull(onT3);
        ArgumentNullException.ThrowIfNull(onT4);
        ArgumentNullException.ThrowIfNull(onT5);
        ArgumentNullException.ThrowIfNull(onT6);
        ArgumentNullException.ThrowIfNull(onT7);
        ArgumentNullException.ThrowIfNull(onT8);
        ArgumentNullException.ThrowIfNull(onT9);
        ArgumentNullException.ThrowIfNull(onT10);
        ArgumentNullException.ThrowIfNull(onT11);
        ArgumentNullException.ThrowIfNull(onT12);
        ArgumentNullException.ThrowIfNull(onT13);
        ArgumentNullException.ThrowIfNull(onT14);
        ArgumentNullException.ThrowIfNull(onT15);
        ArgumentNullException.ThrowIfNull(onT16);
        ArgumentNullException.ThrowIfNull(onT17);
        ArgumentNullException.ThrowIfNull(onT18);
        ArgumentNullException.ThrowIfNull(onT19);
        ArgumentNullException.ThrowIfNull(onT20);
        ArgumentNullException.ThrowIfNull(onT21);
        ArgumentNullException.ThrowIfNull(onT22);
        ArgumentNullException.ThrowIfNull(onT23);
        ArgumentNullException.ThrowIfNull(onT24);
        return caseIndex switch
        {
            1 => onT0(value0),
            2 => onT1(value1),
            3 => onT2(value2),
            4 => onT3(value3),
            5 => onT4(value4),
            6 => onT5(value5),
            7 => onT6(value6),
            8 => onT7(value7),
            9 => onT8(value8),
            10 => onT9(value9),
            11 => onT10(value10),
            12 => onT11(value11),
            13 => onT12(value12),
            14 => onT13(value13),
            15 => onT14(value14),
            16 => onT15(value15),
            17 => onT16(value16),
            18 => onT17(value17),
            19 => onT18(value18),
            20 => onT19(value19),
            21 => onT20(value20),
            22 => onT21(value21),
            23 => onT22(value22),
            24 => onT23(value23),
            25 => onT24(value24),
            _ => throw InvalidCaseForOperation(),
        };
    }

    public void Switch(
        Action<T0> onT0,
        Action<T1> onT1,
        Action<T2> onT2,
        Action<T3> onT3,
        Action<T4> onT4,
        Action<T5> onT5,
        Action<T6> onT6,
        Action<T7> onT7,
        Action<T8> onT8,
        Action<T9> onT9,
        Action<T10> onT10,
        Action<T11> onT11,
        Action<T12> onT12,
        Action<T13> onT13,
        Action<T14> onT14,
        Action<T15> onT15,
        Action<T16> onT16,
        Action<T17> onT17,
        Action<T18> onT18,
        Action<T19> onT19,
        Action<T20> onT20,
        Action<T21> onT21,
        Action<T22> onT22,
        Action<T23> onT23,
        Action<T24> onT24)
    {
        ArgumentNullException.ThrowIfNull(onT0);
        ArgumentNullException.ThrowIfNull(onT1);
        ArgumentNullException.ThrowIfNull(onT2);
        ArgumentNullException.ThrowIfNull(onT3);
        ArgumentNullException.ThrowIfNull(onT4);
        ArgumentNullException.ThrowIfNull(onT5);
        ArgumentNullException.ThrowIfNull(onT6);
        ArgumentNullException.ThrowIfNull(onT7);
        ArgumentNullException.ThrowIfNull(onT8);
        ArgumentNullException.ThrowIfNull(onT9);
        ArgumentNullException.ThrowIfNull(onT10);
        ArgumentNullException.ThrowIfNull(onT11);
        ArgumentNullException.ThrowIfNull(onT12);
        ArgumentNullException.ThrowIfNull(onT13);
        ArgumentNullException.ThrowIfNull(onT14);
        ArgumentNullException.ThrowIfNull(onT15);
        ArgumentNullException.ThrowIfNull(onT16);
        ArgumentNullException.ThrowIfNull(onT17);
        ArgumentNullException.ThrowIfNull(onT18);
        ArgumentNullException.ThrowIfNull(onT19);
        ArgumentNullException.ThrowIfNull(onT20);
        ArgumentNullException.ThrowIfNull(onT21);
        ArgumentNullException.ThrowIfNull(onT22);
        ArgumentNullException.ThrowIfNull(onT23);
        ArgumentNullException.ThrowIfNull(onT24);
        switch (caseIndex)
        {
            case 1:
                onT0(value0);
                return;
            case 2:
                onT1(value1);
                return;
            case 3:
                onT2(value2);
                return;
            case 4:
                onT3(value3);
                return;
            case 5:
                onT4(value4);
                return;
            case 6:
                onT5(value5);
                return;
            case 7:
                onT6(value6);
                return;
            case 8:
                onT7(value7);
                return;
            case 9:
                onT8(value8);
                return;
            case 10:
                onT9(value9);
                return;
            case 11:
                onT10(value10);
                return;
            case 12:
                onT11(value11);
                return;
            case 13:
                onT12(value12);
                return;
            case 14:
                onT13(value13);
                return;
            case 15:
                onT14(value14);
                return;
            case 16:
                onT15(value15);
                return;
            case 17:
                onT16(value16);
                return;
            case 18:
                onT17(value17);
                return;
            case 19:
                onT18(value18);
                return;
            case 20:
                onT19(value19);
                return;
            case 21:
                onT20(value20);
                return;
            case 22:
                onT21(value21);
                return;
            case 23:
                onT22(value22);
                return;
            case 24:
                onT23(value23);
                return;
            case 25:
                onT24(value24);
                return;
            default:
                throw InvalidCaseForOperation();
        }
    }

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24>(T0 value) =>
        FromT0(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24>(T1 value) =>
        FromT1(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24>(T2 value) =>
        FromT2(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24>(T3 value) =>
        FromT3(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24>(T4 value) =>
        FromT4(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24>(T5 value) =>
        FromT5(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24>(T6 value) =>
        FromT6(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24>(T7 value) =>
        FromT7(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24>(T8 value) =>
        FromT8(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24>(T9 value) =>
        FromT9(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24>(T10 value) =>
        FromT10(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24>(T11 value) =>
        FromT11(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24>(T12 value) =>
        FromT12(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24>(T13 value) =>
        FromT13(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24>(T14 value) =>
        FromT14(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24>(T15 value) =>
        FromT15(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24>(T16 value) =>
        FromT16(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24>(T17 value) =>
        FromT17(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24>(T18 value) =>
        FromT18(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24>(T19 value) =>
        FromT19(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24>(T20 value) =>
        FromT20(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24>(T21 value) =>
        FromT21(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24>(T22 value) =>
        FromT22(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24>(T23 value) =>
        FromT23(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24>(T24 value) =>
        FromT24(value);

    public bool Equals(BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24> other) =>
        caseIndex == other.caseIndex
        && caseIndex switch
        {
            0 => true,
            1 => EqualityComparer<T0>.Default.Equals(value0, other.value0),
            2 => EqualityComparer<T1>.Default.Equals(value1, other.value1),
            3 => EqualityComparer<T2>.Default.Equals(value2, other.value2),
            4 => EqualityComparer<T3>.Default.Equals(value3, other.value3),
            5 => EqualityComparer<T4>.Default.Equals(value4, other.value4),
            6 => EqualityComparer<T5>.Default.Equals(value5, other.value5),
            7 => EqualityComparer<T6>.Default.Equals(value6, other.value6),
            8 => EqualityComparer<T7>.Default.Equals(value7, other.value7),
            9 => EqualityComparer<T8>.Default.Equals(value8, other.value8),
            10 => EqualityComparer<T9>.Default.Equals(value9, other.value9),
            11 => EqualityComparer<T10>.Default.Equals(value10, other.value10),
            12 => EqualityComparer<T11>.Default.Equals(value11, other.value11),
            13 => EqualityComparer<T12>.Default.Equals(value12, other.value12),
            14 => EqualityComparer<T13>.Default.Equals(value13, other.value13),
            15 => EqualityComparer<T14>.Default.Equals(value14, other.value14),
            16 => EqualityComparer<T15>.Default.Equals(value15, other.value15),
            17 => EqualityComparer<T16>.Default.Equals(value16, other.value16),
            18 => EqualityComparer<T17>.Default.Equals(value17, other.value17),
            19 => EqualityComparer<T18>.Default.Equals(value18, other.value18),
            20 => EqualityComparer<T19>.Default.Equals(value19, other.value19),
            21 => EqualityComparer<T20>.Default.Equals(value20, other.value20),
            22 => EqualityComparer<T21>.Default.Equals(value21, other.value21),
            23 => EqualityComparer<T22>.Default.Equals(value22, other.value22),
            24 => EqualityComparer<T23>.Default.Equals(value23, other.value23),
            25 => EqualityComparer<T24>.Default.Equals(value24, other.value24),
            _ => false,
        };

    public override bool Equals(object? obj) =>
        obj is BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24> other && Equals(other);

    public override int GetHashCode() =>
        caseIndex switch
        {
            0 => 0,
            1 => HashCode.Combine(1, EqualityComparer<T0>.Default.GetHashCode(value0!)),
            2 => HashCode.Combine(2, EqualityComparer<T1>.Default.GetHashCode(value1!)),
            3 => HashCode.Combine(3, EqualityComparer<T2>.Default.GetHashCode(value2!)),
            4 => HashCode.Combine(4, EqualityComparer<T3>.Default.GetHashCode(value3!)),
            5 => HashCode.Combine(5, EqualityComparer<T4>.Default.GetHashCode(value4!)),
            6 => HashCode.Combine(6, EqualityComparer<T5>.Default.GetHashCode(value5!)),
            7 => HashCode.Combine(7, EqualityComparer<T6>.Default.GetHashCode(value6!)),
            8 => HashCode.Combine(8, EqualityComparer<T7>.Default.GetHashCode(value7!)),
            9 => HashCode.Combine(9, EqualityComparer<T8>.Default.GetHashCode(value8!)),
            10 => HashCode.Combine(10, EqualityComparer<T9>.Default.GetHashCode(value9!)),
            11 => HashCode.Combine(11, EqualityComparer<T10>.Default.GetHashCode(value10!)),
            12 => HashCode.Combine(12, EqualityComparer<T11>.Default.GetHashCode(value11!)),
            13 => HashCode.Combine(13, EqualityComparer<T12>.Default.GetHashCode(value12!)),
            14 => HashCode.Combine(14, EqualityComparer<T13>.Default.GetHashCode(value13!)),
            15 => HashCode.Combine(15, EqualityComparer<T14>.Default.GetHashCode(value14!)),
            16 => HashCode.Combine(16, EqualityComparer<T15>.Default.GetHashCode(value15!)),
            17 => HashCode.Combine(17, EqualityComparer<T16>.Default.GetHashCode(value16!)),
            18 => HashCode.Combine(18, EqualityComparer<T17>.Default.GetHashCode(value17!)),
            19 => HashCode.Combine(19, EqualityComparer<T18>.Default.GetHashCode(value18!)),
            20 => HashCode.Combine(20, EqualityComparer<T19>.Default.GetHashCode(value19!)),
            21 => HashCode.Combine(21, EqualityComparer<T20>.Default.GetHashCode(value20!)),
            22 => HashCode.Combine(22, EqualityComparer<T21>.Default.GetHashCode(value21!)),
            23 => HashCode.Combine(23, EqualityComparer<T22>.Default.GetHashCode(value22!)),
            24 => HashCode.Combine(24, EqualityComparer<T23>.Default.GetHashCode(value23!)),
            25 => HashCode.Combine(25, EqualityComparer<T24>.Default.GetHashCode(value24!)),
            _ => 0,
        };

    public static bool operator ==(BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24> left, BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24> right) =>
        left.Equals(right);

    public static bool operator !=(BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24> left, BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24> right) =>
        !left.Equals(right);

    internal int ActiveCaseForCodec => caseIndex switch
    {
        1 => 0,
        2 => 1,
        3 => 2,
        4 => 3,
        5 => 4,
        6 => 5,
        7 => 6,
        8 => 7,
        9 => 8,
        10 => 9,
        11 => 10,
        12 => 11,
        13 => 12,
        14 => 13,
        15 => 14,
        16 => 15,
        17 => 16,
        18 => 17,
        19 => 18,
        20 => 19,
        21 => 20,
        22 => 21,
        23 => 22,
        24 => 23,
        25 => 24,
        _ => throw InvalidCaseForOperation(),
    };

    internal object? ValueForCodec => caseIndex switch
    {
        1 => value0,
        2 => value1,
        3 => value2,
        4 => value3,
        5 => value4,
        6 => value5,
        7 => value6,
        8 => value7,
        9 => value8,
        10 => value9,
        11 => value10,
        12 => value11,
        13 => value12,
        14 => value13,
        15 => value14,
        16 => value15,
        17 => value16,
        18 => value17,
        19 => value18,
        20 => value19,
        21 => value20,
        22 => value21,
        23 => value22,
        24 => value23,
        25 => value24,
        _ => throw InvalidCaseForOperation(),
    };

    private InvalidOperationException InvalidCase(int requested) =>
        new(
            caseIndex == 0
                ? "The BAML union is uninitialized."
                : $"The BAML union does not contain T{requested}.");

    private InvalidOperationException InvalidCaseForOperation() =>
        new("The BAML union is uninitialized.");
}

public readonly struct BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25> : IEquatable<BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25>>
{
    private readonly byte caseIndex;
    private readonly T0 value0;
    private readonly T1 value1;
    private readonly T2 value2;
    private readonly T3 value3;
    private readonly T4 value4;
    private readonly T5 value5;
    private readonly T6 value6;
    private readonly T7 value7;
    private readonly T8 value8;
    private readonly T9 value9;
    private readonly T10 value10;
    private readonly T11 value11;
    private readonly T12 value12;
    private readonly T13 value13;
    private readonly T14 value14;
    private readonly T15 value15;
    private readonly T16 value16;
    private readonly T17 value17;
    private readonly T18 value18;
    private readonly T19 value19;
    private readonly T20 value20;
    private readonly T21 value21;
    private readonly T22 value22;
    private readonly T23 value23;
    private readonly T24 value24;
    private readonly T25 value25;

    private BamlUnion(byte caseIndex, T0 value0, T1 value1, T2 value2, T3 value3, T4 value4, T5 value5, T6 value6, T7 value7, T8 value8, T9 value9, T10 value10, T11 value11, T12 value12, T13 value13, T14 value14, T15 value15, T16 value16, T17 value17, T18 value18, T19 value19, T20 value20, T21 value21, T22 value22, T23 value23, T24 value24, T25 value25)
    {
        this.caseIndex = caseIndex;
        this.value0 = value0;
        this.value1 = value1;
        this.value2 = value2;
        this.value3 = value3;
        this.value4 = value4;
        this.value5 = value5;
        this.value6 = value6;
        this.value7 = value7;
        this.value8 = value8;
        this.value9 = value9;
        this.value10 = value10;
        this.value11 = value11;
        this.value12 = value12;
        this.value13 = value13;
        this.value14 = value14;
        this.value15 = value15;
        this.value16 = value16;
        this.value17 = value17;
        this.value18 = value18;
        this.value19 = value19;
        this.value20 = value20;
        this.value21 = value21;
        this.value22 = value22;
        this.value23 = value23;
        this.value24 = value24;
        this.value25 = value25;
    }

    public bool IsT0 => caseIndex == 1;

    public T0 AsT0 => caseIndex == 1
        ? value0
        : throw InvalidCase(0);

    public bool IsT1 => caseIndex == 2;

    public T1 AsT1 => caseIndex == 2
        ? value1
        : throw InvalidCase(1);

    public bool IsT2 => caseIndex == 3;

    public T2 AsT2 => caseIndex == 3
        ? value2
        : throw InvalidCase(2);

    public bool IsT3 => caseIndex == 4;

    public T3 AsT3 => caseIndex == 4
        ? value3
        : throw InvalidCase(3);

    public bool IsT4 => caseIndex == 5;

    public T4 AsT4 => caseIndex == 5
        ? value4
        : throw InvalidCase(4);

    public bool IsT5 => caseIndex == 6;

    public T5 AsT5 => caseIndex == 6
        ? value5
        : throw InvalidCase(5);

    public bool IsT6 => caseIndex == 7;

    public T6 AsT6 => caseIndex == 7
        ? value6
        : throw InvalidCase(6);

    public bool IsT7 => caseIndex == 8;

    public T7 AsT7 => caseIndex == 8
        ? value7
        : throw InvalidCase(7);

    public bool IsT8 => caseIndex == 9;

    public T8 AsT8 => caseIndex == 9
        ? value8
        : throw InvalidCase(8);

    public bool IsT9 => caseIndex == 10;

    public T9 AsT9 => caseIndex == 10
        ? value9
        : throw InvalidCase(9);

    public bool IsT10 => caseIndex == 11;

    public T10 AsT10 => caseIndex == 11
        ? value10
        : throw InvalidCase(10);

    public bool IsT11 => caseIndex == 12;

    public T11 AsT11 => caseIndex == 12
        ? value11
        : throw InvalidCase(11);

    public bool IsT12 => caseIndex == 13;

    public T12 AsT12 => caseIndex == 13
        ? value12
        : throw InvalidCase(12);

    public bool IsT13 => caseIndex == 14;

    public T13 AsT13 => caseIndex == 14
        ? value13
        : throw InvalidCase(13);

    public bool IsT14 => caseIndex == 15;

    public T14 AsT14 => caseIndex == 15
        ? value14
        : throw InvalidCase(14);

    public bool IsT15 => caseIndex == 16;

    public T15 AsT15 => caseIndex == 16
        ? value15
        : throw InvalidCase(15);

    public bool IsT16 => caseIndex == 17;

    public T16 AsT16 => caseIndex == 17
        ? value16
        : throw InvalidCase(16);

    public bool IsT17 => caseIndex == 18;

    public T17 AsT17 => caseIndex == 18
        ? value17
        : throw InvalidCase(17);

    public bool IsT18 => caseIndex == 19;

    public T18 AsT18 => caseIndex == 19
        ? value18
        : throw InvalidCase(18);

    public bool IsT19 => caseIndex == 20;

    public T19 AsT19 => caseIndex == 20
        ? value19
        : throw InvalidCase(19);

    public bool IsT20 => caseIndex == 21;

    public T20 AsT20 => caseIndex == 21
        ? value20
        : throw InvalidCase(20);

    public bool IsT21 => caseIndex == 22;

    public T21 AsT21 => caseIndex == 22
        ? value21
        : throw InvalidCase(21);

    public bool IsT22 => caseIndex == 23;

    public T22 AsT22 => caseIndex == 23
        ? value22
        : throw InvalidCase(22);

    public bool IsT23 => caseIndex == 24;

    public T23 AsT23 => caseIndex == 24
        ? value23
        : throw InvalidCase(23);

    public bool IsT24 => caseIndex == 25;

    public T24 AsT24 => caseIndex == 25
        ? value24
        : throw InvalidCase(24);

    public bool IsT25 => caseIndex == 26;

    public T25 AsT25 => caseIndex == 26
        ? value25
        : throw InvalidCase(25);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25> FromT0(T0 value) =>
        new(1, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25> FromT1(T1 value) =>
        new(2, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25> FromT2(T2 value) =>
        new(3, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25> FromT3(T3 value) =>
        new(4, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25> FromT4(T4 value) =>
        new(5, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25> FromT5(T5 value) =>
        new(6, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25> FromT6(T6 value) =>
        new(7, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25> FromT7(T7 value) =>
        new(8, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25> FromT8(T8 value) =>
        new(9, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25> FromT9(T9 value) =>
        new(10, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25> FromT10(T10 value) =>
        new(11, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25> FromT11(T11 value) =>
        new(12, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25> FromT12(T12 value) =>
        new(13, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25> FromT13(T13 value) =>
        new(14, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25> FromT14(T14 value) =>
        new(15, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25> FromT15(T15 value) =>
        new(16, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25> FromT16(T16 value) =>
        new(17, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25> FromT17(T17 value) =>
        new(18, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25> FromT18(T18 value) =>
        new(19, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25> FromT19(T19 value) =>
        new(20, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25> FromT20(T20 value) =>
        new(21, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25> FromT21(T21 value) =>
        new(22, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25> FromT22(T22 value) =>
        new(23, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25> FromT23(T23 value) =>
        new(24, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25> FromT24(T24 value) =>
        new(25, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25> FromT25(T25 value) =>
        new(26, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value);

    public TResult Match<TResult>(
        Func<T0, TResult> onT0,
        Func<T1, TResult> onT1,
        Func<T2, TResult> onT2,
        Func<T3, TResult> onT3,
        Func<T4, TResult> onT4,
        Func<T5, TResult> onT5,
        Func<T6, TResult> onT6,
        Func<T7, TResult> onT7,
        Func<T8, TResult> onT8,
        Func<T9, TResult> onT9,
        Func<T10, TResult> onT10,
        Func<T11, TResult> onT11,
        Func<T12, TResult> onT12,
        Func<T13, TResult> onT13,
        Func<T14, TResult> onT14,
        Func<T15, TResult> onT15,
        Func<T16, TResult> onT16,
        Func<T17, TResult> onT17,
        Func<T18, TResult> onT18,
        Func<T19, TResult> onT19,
        Func<T20, TResult> onT20,
        Func<T21, TResult> onT21,
        Func<T22, TResult> onT22,
        Func<T23, TResult> onT23,
        Func<T24, TResult> onT24,
        Func<T25, TResult> onT25)
    {
        ArgumentNullException.ThrowIfNull(onT0);
        ArgumentNullException.ThrowIfNull(onT1);
        ArgumentNullException.ThrowIfNull(onT2);
        ArgumentNullException.ThrowIfNull(onT3);
        ArgumentNullException.ThrowIfNull(onT4);
        ArgumentNullException.ThrowIfNull(onT5);
        ArgumentNullException.ThrowIfNull(onT6);
        ArgumentNullException.ThrowIfNull(onT7);
        ArgumentNullException.ThrowIfNull(onT8);
        ArgumentNullException.ThrowIfNull(onT9);
        ArgumentNullException.ThrowIfNull(onT10);
        ArgumentNullException.ThrowIfNull(onT11);
        ArgumentNullException.ThrowIfNull(onT12);
        ArgumentNullException.ThrowIfNull(onT13);
        ArgumentNullException.ThrowIfNull(onT14);
        ArgumentNullException.ThrowIfNull(onT15);
        ArgumentNullException.ThrowIfNull(onT16);
        ArgumentNullException.ThrowIfNull(onT17);
        ArgumentNullException.ThrowIfNull(onT18);
        ArgumentNullException.ThrowIfNull(onT19);
        ArgumentNullException.ThrowIfNull(onT20);
        ArgumentNullException.ThrowIfNull(onT21);
        ArgumentNullException.ThrowIfNull(onT22);
        ArgumentNullException.ThrowIfNull(onT23);
        ArgumentNullException.ThrowIfNull(onT24);
        ArgumentNullException.ThrowIfNull(onT25);
        return caseIndex switch
        {
            1 => onT0(value0),
            2 => onT1(value1),
            3 => onT2(value2),
            4 => onT3(value3),
            5 => onT4(value4),
            6 => onT5(value5),
            7 => onT6(value6),
            8 => onT7(value7),
            9 => onT8(value8),
            10 => onT9(value9),
            11 => onT10(value10),
            12 => onT11(value11),
            13 => onT12(value12),
            14 => onT13(value13),
            15 => onT14(value14),
            16 => onT15(value15),
            17 => onT16(value16),
            18 => onT17(value17),
            19 => onT18(value18),
            20 => onT19(value19),
            21 => onT20(value20),
            22 => onT21(value21),
            23 => onT22(value22),
            24 => onT23(value23),
            25 => onT24(value24),
            26 => onT25(value25),
            _ => throw InvalidCaseForOperation(),
        };
    }

    public void Switch(
        Action<T0> onT0,
        Action<T1> onT1,
        Action<T2> onT2,
        Action<T3> onT3,
        Action<T4> onT4,
        Action<T5> onT5,
        Action<T6> onT6,
        Action<T7> onT7,
        Action<T8> onT8,
        Action<T9> onT9,
        Action<T10> onT10,
        Action<T11> onT11,
        Action<T12> onT12,
        Action<T13> onT13,
        Action<T14> onT14,
        Action<T15> onT15,
        Action<T16> onT16,
        Action<T17> onT17,
        Action<T18> onT18,
        Action<T19> onT19,
        Action<T20> onT20,
        Action<T21> onT21,
        Action<T22> onT22,
        Action<T23> onT23,
        Action<T24> onT24,
        Action<T25> onT25)
    {
        ArgumentNullException.ThrowIfNull(onT0);
        ArgumentNullException.ThrowIfNull(onT1);
        ArgumentNullException.ThrowIfNull(onT2);
        ArgumentNullException.ThrowIfNull(onT3);
        ArgumentNullException.ThrowIfNull(onT4);
        ArgumentNullException.ThrowIfNull(onT5);
        ArgumentNullException.ThrowIfNull(onT6);
        ArgumentNullException.ThrowIfNull(onT7);
        ArgumentNullException.ThrowIfNull(onT8);
        ArgumentNullException.ThrowIfNull(onT9);
        ArgumentNullException.ThrowIfNull(onT10);
        ArgumentNullException.ThrowIfNull(onT11);
        ArgumentNullException.ThrowIfNull(onT12);
        ArgumentNullException.ThrowIfNull(onT13);
        ArgumentNullException.ThrowIfNull(onT14);
        ArgumentNullException.ThrowIfNull(onT15);
        ArgumentNullException.ThrowIfNull(onT16);
        ArgumentNullException.ThrowIfNull(onT17);
        ArgumentNullException.ThrowIfNull(onT18);
        ArgumentNullException.ThrowIfNull(onT19);
        ArgumentNullException.ThrowIfNull(onT20);
        ArgumentNullException.ThrowIfNull(onT21);
        ArgumentNullException.ThrowIfNull(onT22);
        ArgumentNullException.ThrowIfNull(onT23);
        ArgumentNullException.ThrowIfNull(onT24);
        ArgumentNullException.ThrowIfNull(onT25);
        switch (caseIndex)
        {
            case 1:
                onT0(value0);
                return;
            case 2:
                onT1(value1);
                return;
            case 3:
                onT2(value2);
                return;
            case 4:
                onT3(value3);
                return;
            case 5:
                onT4(value4);
                return;
            case 6:
                onT5(value5);
                return;
            case 7:
                onT6(value6);
                return;
            case 8:
                onT7(value7);
                return;
            case 9:
                onT8(value8);
                return;
            case 10:
                onT9(value9);
                return;
            case 11:
                onT10(value10);
                return;
            case 12:
                onT11(value11);
                return;
            case 13:
                onT12(value12);
                return;
            case 14:
                onT13(value13);
                return;
            case 15:
                onT14(value14);
                return;
            case 16:
                onT15(value15);
                return;
            case 17:
                onT16(value16);
                return;
            case 18:
                onT17(value17);
                return;
            case 19:
                onT18(value18);
                return;
            case 20:
                onT19(value19);
                return;
            case 21:
                onT20(value20);
                return;
            case 22:
                onT21(value21);
                return;
            case 23:
                onT22(value22);
                return;
            case 24:
                onT23(value23);
                return;
            case 25:
                onT24(value24);
                return;
            case 26:
                onT25(value25);
                return;
            default:
                throw InvalidCaseForOperation();
        }
    }

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25>(T0 value) =>
        FromT0(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25>(T1 value) =>
        FromT1(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25>(T2 value) =>
        FromT2(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25>(T3 value) =>
        FromT3(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25>(T4 value) =>
        FromT4(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25>(T5 value) =>
        FromT5(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25>(T6 value) =>
        FromT6(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25>(T7 value) =>
        FromT7(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25>(T8 value) =>
        FromT8(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25>(T9 value) =>
        FromT9(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25>(T10 value) =>
        FromT10(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25>(T11 value) =>
        FromT11(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25>(T12 value) =>
        FromT12(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25>(T13 value) =>
        FromT13(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25>(T14 value) =>
        FromT14(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25>(T15 value) =>
        FromT15(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25>(T16 value) =>
        FromT16(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25>(T17 value) =>
        FromT17(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25>(T18 value) =>
        FromT18(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25>(T19 value) =>
        FromT19(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25>(T20 value) =>
        FromT20(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25>(T21 value) =>
        FromT21(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25>(T22 value) =>
        FromT22(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25>(T23 value) =>
        FromT23(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25>(T24 value) =>
        FromT24(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25>(T25 value) =>
        FromT25(value);

    public bool Equals(BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25> other) =>
        caseIndex == other.caseIndex
        && caseIndex switch
        {
            0 => true,
            1 => EqualityComparer<T0>.Default.Equals(value0, other.value0),
            2 => EqualityComparer<T1>.Default.Equals(value1, other.value1),
            3 => EqualityComparer<T2>.Default.Equals(value2, other.value2),
            4 => EqualityComparer<T3>.Default.Equals(value3, other.value3),
            5 => EqualityComparer<T4>.Default.Equals(value4, other.value4),
            6 => EqualityComparer<T5>.Default.Equals(value5, other.value5),
            7 => EqualityComparer<T6>.Default.Equals(value6, other.value6),
            8 => EqualityComparer<T7>.Default.Equals(value7, other.value7),
            9 => EqualityComparer<T8>.Default.Equals(value8, other.value8),
            10 => EqualityComparer<T9>.Default.Equals(value9, other.value9),
            11 => EqualityComparer<T10>.Default.Equals(value10, other.value10),
            12 => EqualityComparer<T11>.Default.Equals(value11, other.value11),
            13 => EqualityComparer<T12>.Default.Equals(value12, other.value12),
            14 => EqualityComparer<T13>.Default.Equals(value13, other.value13),
            15 => EqualityComparer<T14>.Default.Equals(value14, other.value14),
            16 => EqualityComparer<T15>.Default.Equals(value15, other.value15),
            17 => EqualityComparer<T16>.Default.Equals(value16, other.value16),
            18 => EqualityComparer<T17>.Default.Equals(value17, other.value17),
            19 => EqualityComparer<T18>.Default.Equals(value18, other.value18),
            20 => EqualityComparer<T19>.Default.Equals(value19, other.value19),
            21 => EqualityComparer<T20>.Default.Equals(value20, other.value20),
            22 => EqualityComparer<T21>.Default.Equals(value21, other.value21),
            23 => EqualityComparer<T22>.Default.Equals(value22, other.value22),
            24 => EqualityComparer<T23>.Default.Equals(value23, other.value23),
            25 => EqualityComparer<T24>.Default.Equals(value24, other.value24),
            26 => EqualityComparer<T25>.Default.Equals(value25, other.value25),
            _ => false,
        };

    public override bool Equals(object? obj) =>
        obj is BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25> other && Equals(other);

    public override int GetHashCode() =>
        caseIndex switch
        {
            0 => 0,
            1 => HashCode.Combine(1, EqualityComparer<T0>.Default.GetHashCode(value0!)),
            2 => HashCode.Combine(2, EqualityComparer<T1>.Default.GetHashCode(value1!)),
            3 => HashCode.Combine(3, EqualityComparer<T2>.Default.GetHashCode(value2!)),
            4 => HashCode.Combine(4, EqualityComparer<T3>.Default.GetHashCode(value3!)),
            5 => HashCode.Combine(5, EqualityComparer<T4>.Default.GetHashCode(value4!)),
            6 => HashCode.Combine(6, EqualityComparer<T5>.Default.GetHashCode(value5!)),
            7 => HashCode.Combine(7, EqualityComparer<T6>.Default.GetHashCode(value6!)),
            8 => HashCode.Combine(8, EqualityComparer<T7>.Default.GetHashCode(value7!)),
            9 => HashCode.Combine(9, EqualityComparer<T8>.Default.GetHashCode(value8!)),
            10 => HashCode.Combine(10, EqualityComparer<T9>.Default.GetHashCode(value9!)),
            11 => HashCode.Combine(11, EqualityComparer<T10>.Default.GetHashCode(value10!)),
            12 => HashCode.Combine(12, EqualityComparer<T11>.Default.GetHashCode(value11!)),
            13 => HashCode.Combine(13, EqualityComparer<T12>.Default.GetHashCode(value12!)),
            14 => HashCode.Combine(14, EqualityComparer<T13>.Default.GetHashCode(value13!)),
            15 => HashCode.Combine(15, EqualityComparer<T14>.Default.GetHashCode(value14!)),
            16 => HashCode.Combine(16, EqualityComparer<T15>.Default.GetHashCode(value15!)),
            17 => HashCode.Combine(17, EqualityComparer<T16>.Default.GetHashCode(value16!)),
            18 => HashCode.Combine(18, EqualityComparer<T17>.Default.GetHashCode(value17!)),
            19 => HashCode.Combine(19, EqualityComparer<T18>.Default.GetHashCode(value18!)),
            20 => HashCode.Combine(20, EqualityComparer<T19>.Default.GetHashCode(value19!)),
            21 => HashCode.Combine(21, EqualityComparer<T20>.Default.GetHashCode(value20!)),
            22 => HashCode.Combine(22, EqualityComparer<T21>.Default.GetHashCode(value21!)),
            23 => HashCode.Combine(23, EqualityComparer<T22>.Default.GetHashCode(value22!)),
            24 => HashCode.Combine(24, EqualityComparer<T23>.Default.GetHashCode(value23!)),
            25 => HashCode.Combine(25, EqualityComparer<T24>.Default.GetHashCode(value24!)),
            26 => HashCode.Combine(26, EqualityComparer<T25>.Default.GetHashCode(value25!)),
            _ => 0,
        };

    public static bool operator ==(BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25> left, BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25> right) =>
        left.Equals(right);

    public static bool operator !=(BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25> left, BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25> right) =>
        !left.Equals(right);

    internal int ActiveCaseForCodec => caseIndex switch
    {
        1 => 0,
        2 => 1,
        3 => 2,
        4 => 3,
        5 => 4,
        6 => 5,
        7 => 6,
        8 => 7,
        9 => 8,
        10 => 9,
        11 => 10,
        12 => 11,
        13 => 12,
        14 => 13,
        15 => 14,
        16 => 15,
        17 => 16,
        18 => 17,
        19 => 18,
        20 => 19,
        21 => 20,
        22 => 21,
        23 => 22,
        24 => 23,
        25 => 24,
        26 => 25,
        _ => throw InvalidCaseForOperation(),
    };

    internal object? ValueForCodec => caseIndex switch
    {
        1 => value0,
        2 => value1,
        3 => value2,
        4 => value3,
        5 => value4,
        6 => value5,
        7 => value6,
        8 => value7,
        9 => value8,
        10 => value9,
        11 => value10,
        12 => value11,
        13 => value12,
        14 => value13,
        15 => value14,
        16 => value15,
        17 => value16,
        18 => value17,
        19 => value18,
        20 => value19,
        21 => value20,
        22 => value21,
        23 => value22,
        24 => value23,
        25 => value24,
        26 => value25,
        _ => throw InvalidCaseForOperation(),
    };

    private InvalidOperationException InvalidCase(int requested) =>
        new(
            caseIndex == 0
                ? "The BAML union is uninitialized."
                : $"The BAML union does not contain T{requested}.");

    private InvalidOperationException InvalidCaseForOperation() =>
        new("The BAML union is uninitialized.");
}

public readonly struct BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26> : IEquatable<BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26>>
{
    private readonly byte caseIndex;
    private readonly T0 value0;
    private readonly T1 value1;
    private readonly T2 value2;
    private readonly T3 value3;
    private readonly T4 value4;
    private readonly T5 value5;
    private readonly T6 value6;
    private readonly T7 value7;
    private readonly T8 value8;
    private readonly T9 value9;
    private readonly T10 value10;
    private readonly T11 value11;
    private readonly T12 value12;
    private readonly T13 value13;
    private readonly T14 value14;
    private readonly T15 value15;
    private readonly T16 value16;
    private readonly T17 value17;
    private readonly T18 value18;
    private readonly T19 value19;
    private readonly T20 value20;
    private readonly T21 value21;
    private readonly T22 value22;
    private readonly T23 value23;
    private readonly T24 value24;
    private readonly T25 value25;
    private readonly T26 value26;

    private BamlUnion(byte caseIndex, T0 value0, T1 value1, T2 value2, T3 value3, T4 value4, T5 value5, T6 value6, T7 value7, T8 value8, T9 value9, T10 value10, T11 value11, T12 value12, T13 value13, T14 value14, T15 value15, T16 value16, T17 value17, T18 value18, T19 value19, T20 value20, T21 value21, T22 value22, T23 value23, T24 value24, T25 value25, T26 value26)
    {
        this.caseIndex = caseIndex;
        this.value0 = value0;
        this.value1 = value1;
        this.value2 = value2;
        this.value3 = value3;
        this.value4 = value4;
        this.value5 = value5;
        this.value6 = value6;
        this.value7 = value7;
        this.value8 = value8;
        this.value9 = value9;
        this.value10 = value10;
        this.value11 = value11;
        this.value12 = value12;
        this.value13 = value13;
        this.value14 = value14;
        this.value15 = value15;
        this.value16 = value16;
        this.value17 = value17;
        this.value18 = value18;
        this.value19 = value19;
        this.value20 = value20;
        this.value21 = value21;
        this.value22 = value22;
        this.value23 = value23;
        this.value24 = value24;
        this.value25 = value25;
        this.value26 = value26;
    }

    public bool IsT0 => caseIndex == 1;

    public T0 AsT0 => caseIndex == 1
        ? value0
        : throw InvalidCase(0);

    public bool IsT1 => caseIndex == 2;

    public T1 AsT1 => caseIndex == 2
        ? value1
        : throw InvalidCase(1);

    public bool IsT2 => caseIndex == 3;

    public T2 AsT2 => caseIndex == 3
        ? value2
        : throw InvalidCase(2);

    public bool IsT3 => caseIndex == 4;

    public T3 AsT3 => caseIndex == 4
        ? value3
        : throw InvalidCase(3);

    public bool IsT4 => caseIndex == 5;

    public T4 AsT4 => caseIndex == 5
        ? value4
        : throw InvalidCase(4);

    public bool IsT5 => caseIndex == 6;

    public T5 AsT5 => caseIndex == 6
        ? value5
        : throw InvalidCase(5);

    public bool IsT6 => caseIndex == 7;

    public T6 AsT6 => caseIndex == 7
        ? value6
        : throw InvalidCase(6);

    public bool IsT7 => caseIndex == 8;

    public T7 AsT7 => caseIndex == 8
        ? value7
        : throw InvalidCase(7);

    public bool IsT8 => caseIndex == 9;

    public T8 AsT8 => caseIndex == 9
        ? value8
        : throw InvalidCase(8);

    public bool IsT9 => caseIndex == 10;

    public T9 AsT9 => caseIndex == 10
        ? value9
        : throw InvalidCase(9);

    public bool IsT10 => caseIndex == 11;

    public T10 AsT10 => caseIndex == 11
        ? value10
        : throw InvalidCase(10);

    public bool IsT11 => caseIndex == 12;

    public T11 AsT11 => caseIndex == 12
        ? value11
        : throw InvalidCase(11);

    public bool IsT12 => caseIndex == 13;

    public T12 AsT12 => caseIndex == 13
        ? value12
        : throw InvalidCase(12);

    public bool IsT13 => caseIndex == 14;

    public T13 AsT13 => caseIndex == 14
        ? value13
        : throw InvalidCase(13);

    public bool IsT14 => caseIndex == 15;

    public T14 AsT14 => caseIndex == 15
        ? value14
        : throw InvalidCase(14);

    public bool IsT15 => caseIndex == 16;

    public T15 AsT15 => caseIndex == 16
        ? value15
        : throw InvalidCase(15);

    public bool IsT16 => caseIndex == 17;

    public T16 AsT16 => caseIndex == 17
        ? value16
        : throw InvalidCase(16);

    public bool IsT17 => caseIndex == 18;

    public T17 AsT17 => caseIndex == 18
        ? value17
        : throw InvalidCase(17);

    public bool IsT18 => caseIndex == 19;

    public T18 AsT18 => caseIndex == 19
        ? value18
        : throw InvalidCase(18);

    public bool IsT19 => caseIndex == 20;

    public T19 AsT19 => caseIndex == 20
        ? value19
        : throw InvalidCase(19);

    public bool IsT20 => caseIndex == 21;

    public T20 AsT20 => caseIndex == 21
        ? value20
        : throw InvalidCase(20);

    public bool IsT21 => caseIndex == 22;

    public T21 AsT21 => caseIndex == 22
        ? value21
        : throw InvalidCase(21);

    public bool IsT22 => caseIndex == 23;

    public T22 AsT22 => caseIndex == 23
        ? value22
        : throw InvalidCase(22);

    public bool IsT23 => caseIndex == 24;

    public T23 AsT23 => caseIndex == 24
        ? value23
        : throw InvalidCase(23);

    public bool IsT24 => caseIndex == 25;

    public T24 AsT24 => caseIndex == 25
        ? value24
        : throw InvalidCase(24);

    public bool IsT25 => caseIndex == 26;

    public T25 AsT25 => caseIndex == 26
        ? value25
        : throw InvalidCase(25);

    public bool IsT26 => caseIndex == 27;

    public T26 AsT26 => caseIndex == 27
        ? value26
        : throw InvalidCase(26);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26> FromT0(T0 value) =>
        new(1, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26> FromT1(T1 value) =>
        new(2, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26> FromT2(T2 value) =>
        new(3, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26> FromT3(T3 value) =>
        new(4, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26> FromT4(T4 value) =>
        new(5, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26> FromT5(T5 value) =>
        new(6, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26> FromT6(T6 value) =>
        new(7, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26> FromT7(T7 value) =>
        new(8, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26> FromT8(T8 value) =>
        new(9, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26> FromT9(T9 value) =>
        new(10, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26> FromT10(T10 value) =>
        new(11, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26> FromT11(T11 value) =>
        new(12, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26> FromT12(T12 value) =>
        new(13, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26> FromT13(T13 value) =>
        new(14, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26> FromT14(T14 value) =>
        new(15, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26> FromT15(T15 value) =>
        new(16, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26> FromT16(T16 value) =>
        new(17, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26> FromT17(T17 value) =>
        new(18, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26> FromT18(T18 value) =>
        new(19, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26> FromT19(T19 value) =>
        new(20, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26> FromT20(T20 value) =>
        new(21, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26> FromT21(T21 value) =>
        new(22, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26> FromT22(T22 value) =>
        new(23, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26> FromT23(T23 value) =>
        new(24, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26> FromT24(T24 value) =>
        new(25, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26> FromT25(T25 value) =>
        new(26, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26> FromT26(T26 value) =>
        new(27, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value);

    public TResult Match<TResult>(
        Func<T0, TResult> onT0,
        Func<T1, TResult> onT1,
        Func<T2, TResult> onT2,
        Func<T3, TResult> onT3,
        Func<T4, TResult> onT4,
        Func<T5, TResult> onT5,
        Func<T6, TResult> onT6,
        Func<T7, TResult> onT7,
        Func<T8, TResult> onT8,
        Func<T9, TResult> onT9,
        Func<T10, TResult> onT10,
        Func<T11, TResult> onT11,
        Func<T12, TResult> onT12,
        Func<T13, TResult> onT13,
        Func<T14, TResult> onT14,
        Func<T15, TResult> onT15,
        Func<T16, TResult> onT16,
        Func<T17, TResult> onT17,
        Func<T18, TResult> onT18,
        Func<T19, TResult> onT19,
        Func<T20, TResult> onT20,
        Func<T21, TResult> onT21,
        Func<T22, TResult> onT22,
        Func<T23, TResult> onT23,
        Func<T24, TResult> onT24,
        Func<T25, TResult> onT25,
        Func<T26, TResult> onT26)
    {
        ArgumentNullException.ThrowIfNull(onT0);
        ArgumentNullException.ThrowIfNull(onT1);
        ArgumentNullException.ThrowIfNull(onT2);
        ArgumentNullException.ThrowIfNull(onT3);
        ArgumentNullException.ThrowIfNull(onT4);
        ArgumentNullException.ThrowIfNull(onT5);
        ArgumentNullException.ThrowIfNull(onT6);
        ArgumentNullException.ThrowIfNull(onT7);
        ArgumentNullException.ThrowIfNull(onT8);
        ArgumentNullException.ThrowIfNull(onT9);
        ArgumentNullException.ThrowIfNull(onT10);
        ArgumentNullException.ThrowIfNull(onT11);
        ArgumentNullException.ThrowIfNull(onT12);
        ArgumentNullException.ThrowIfNull(onT13);
        ArgumentNullException.ThrowIfNull(onT14);
        ArgumentNullException.ThrowIfNull(onT15);
        ArgumentNullException.ThrowIfNull(onT16);
        ArgumentNullException.ThrowIfNull(onT17);
        ArgumentNullException.ThrowIfNull(onT18);
        ArgumentNullException.ThrowIfNull(onT19);
        ArgumentNullException.ThrowIfNull(onT20);
        ArgumentNullException.ThrowIfNull(onT21);
        ArgumentNullException.ThrowIfNull(onT22);
        ArgumentNullException.ThrowIfNull(onT23);
        ArgumentNullException.ThrowIfNull(onT24);
        ArgumentNullException.ThrowIfNull(onT25);
        ArgumentNullException.ThrowIfNull(onT26);
        return caseIndex switch
        {
            1 => onT0(value0),
            2 => onT1(value1),
            3 => onT2(value2),
            4 => onT3(value3),
            5 => onT4(value4),
            6 => onT5(value5),
            7 => onT6(value6),
            8 => onT7(value7),
            9 => onT8(value8),
            10 => onT9(value9),
            11 => onT10(value10),
            12 => onT11(value11),
            13 => onT12(value12),
            14 => onT13(value13),
            15 => onT14(value14),
            16 => onT15(value15),
            17 => onT16(value16),
            18 => onT17(value17),
            19 => onT18(value18),
            20 => onT19(value19),
            21 => onT20(value20),
            22 => onT21(value21),
            23 => onT22(value22),
            24 => onT23(value23),
            25 => onT24(value24),
            26 => onT25(value25),
            27 => onT26(value26),
            _ => throw InvalidCaseForOperation(),
        };
    }

    public void Switch(
        Action<T0> onT0,
        Action<T1> onT1,
        Action<T2> onT2,
        Action<T3> onT3,
        Action<T4> onT4,
        Action<T5> onT5,
        Action<T6> onT6,
        Action<T7> onT7,
        Action<T8> onT8,
        Action<T9> onT9,
        Action<T10> onT10,
        Action<T11> onT11,
        Action<T12> onT12,
        Action<T13> onT13,
        Action<T14> onT14,
        Action<T15> onT15,
        Action<T16> onT16,
        Action<T17> onT17,
        Action<T18> onT18,
        Action<T19> onT19,
        Action<T20> onT20,
        Action<T21> onT21,
        Action<T22> onT22,
        Action<T23> onT23,
        Action<T24> onT24,
        Action<T25> onT25,
        Action<T26> onT26)
    {
        ArgumentNullException.ThrowIfNull(onT0);
        ArgumentNullException.ThrowIfNull(onT1);
        ArgumentNullException.ThrowIfNull(onT2);
        ArgumentNullException.ThrowIfNull(onT3);
        ArgumentNullException.ThrowIfNull(onT4);
        ArgumentNullException.ThrowIfNull(onT5);
        ArgumentNullException.ThrowIfNull(onT6);
        ArgumentNullException.ThrowIfNull(onT7);
        ArgumentNullException.ThrowIfNull(onT8);
        ArgumentNullException.ThrowIfNull(onT9);
        ArgumentNullException.ThrowIfNull(onT10);
        ArgumentNullException.ThrowIfNull(onT11);
        ArgumentNullException.ThrowIfNull(onT12);
        ArgumentNullException.ThrowIfNull(onT13);
        ArgumentNullException.ThrowIfNull(onT14);
        ArgumentNullException.ThrowIfNull(onT15);
        ArgumentNullException.ThrowIfNull(onT16);
        ArgumentNullException.ThrowIfNull(onT17);
        ArgumentNullException.ThrowIfNull(onT18);
        ArgumentNullException.ThrowIfNull(onT19);
        ArgumentNullException.ThrowIfNull(onT20);
        ArgumentNullException.ThrowIfNull(onT21);
        ArgumentNullException.ThrowIfNull(onT22);
        ArgumentNullException.ThrowIfNull(onT23);
        ArgumentNullException.ThrowIfNull(onT24);
        ArgumentNullException.ThrowIfNull(onT25);
        ArgumentNullException.ThrowIfNull(onT26);
        switch (caseIndex)
        {
            case 1:
                onT0(value0);
                return;
            case 2:
                onT1(value1);
                return;
            case 3:
                onT2(value2);
                return;
            case 4:
                onT3(value3);
                return;
            case 5:
                onT4(value4);
                return;
            case 6:
                onT5(value5);
                return;
            case 7:
                onT6(value6);
                return;
            case 8:
                onT7(value7);
                return;
            case 9:
                onT8(value8);
                return;
            case 10:
                onT9(value9);
                return;
            case 11:
                onT10(value10);
                return;
            case 12:
                onT11(value11);
                return;
            case 13:
                onT12(value12);
                return;
            case 14:
                onT13(value13);
                return;
            case 15:
                onT14(value14);
                return;
            case 16:
                onT15(value15);
                return;
            case 17:
                onT16(value16);
                return;
            case 18:
                onT17(value17);
                return;
            case 19:
                onT18(value18);
                return;
            case 20:
                onT19(value19);
                return;
            case 21:
                onT20(value20);
                return;
            case 22:
                onT21(value21);
                return;
            case 23:
                onT22(value22);
                return;
            case 24:
                onT23(value23);
                return;
            case 25:
                onT24(value24);
                return;
            case 26:
                onT25(value25);
                return;
            case 27:
                onT26(value26);
                return;
            default:
                throw InvalidCaseForOperation();
        }
    }

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26>(T0 value) =>
        FromT0(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26>(T1 value) =>
        FromT1(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26>(T2 value) =>
        FromT2(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26>(T3 value) =>
        FromT3(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26>(T4 value) =>
        FromT4(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26>(T5 value) =>
        FromT5(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26>(T6 value) =>
        FromT6(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26>(T7 value) =>
        FromT7(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26>(T8 value) =>
        FromT8(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26>(T9 value) =>
        FromT9(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26>(T10 value) =>
        FromT10(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26>(T11 value) =>
        FromT11(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26>(T12 value) =>
        FromT12(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26>(T13 value) =>
        FromT13(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26>(T14 value) =>
        FromT14(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26>(T15 value) =>
        FromT15(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26>(T16 value) =>
        FromT16(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26>(T17 value) =>
        FromT17(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26>(T18 value) =>
        FromT18(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26>(T19 value) =>
        FromT19(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26>(T20 value) =>
        FromT20(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26>(T21 value) =>
        FromT21(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26>(T22 value) =>
        FromT22(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26>(T23 value) =>
        FromT23(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26>(T24 value) =>
        FromT24(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26>(T25 value) =>
        FromT25(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26>(T26 value) =>
        FromT26(value);

    public bool Equals(BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26> other) =>
        caseIndex == other.caseIndex
        && caseIndex switch
        {
            0 => true,
            1 => EqualityComparer<T0>.Default.Equals(value0, other.value0),
            2 => EqualityComparer<T1>.Default.Equals(value1, other.value1),
            3 => EqualityComparer<T2>.Default.Equals(value2, other.value2),
            4 => EqualityComparer<T3>.Default.Equals(value3, other.value3),
            5 => EqualityComparer<T4>.Default.Equals(value4, other.value4),
            6 => EqualityComparer<T5>.Default.Equals(value5, other.value5),
            7 => EqualityComparer<T6>.Default.Equals(value6, other.value6),
            8 => EqualityComparer<T7>.Default.Equals(value7, other.value7),
            9 => EqualityComparer<T8>.Default.Equals(value8, other.value8),
            10 => EqualityComparer<T9>.Default.Equals(value9, other.value9),
            11 => EqualityComparer<T10>.Default.Equals(value10, other.value10),
            12 => EqualityComparer<T11>.Default.Equals(value11, other.value11),
            13 => EqualityComparer<T12>.Default.Equals(value12, other.value12),
            14 => EqualityComparer<T13>.Default.Equals(value13, other.value13),
            15 => EqualityComparer<T14>.Default.Equals(value14, other.value14),
            16 => EqualityComparer<T15>.Default.Equals(value15, other.value15),
            17 => EqualityComparer<T16>.Default.Equals(value16, other.value16),
            18 => EqualityComparer<T17>.Default.Equals(value17, other.value17),
            19 => EqualityComparer<T18>.Default.Equals(value18, other.value18),
            20 => EqualityComparer<T19>.Default.Equals(value19, other.value19),
            21 => EqualityComparer<T20>.Default.Equals(value20, other.value20),
            22 => EqualityComparer<T21>.Default.Equals(value21, other.value21),
            23 => EqualityComparer<T22>.Default.Equals(value22, other.value22),
            24 => EqualityComparer<T23>.Default.Equals(value23, other.value23),
            25 => EqualityComparer<T24>.Default.Equals(value24, other.value24),
            26 => EqualityComparer<T25>.Default.Equals(value25, other.value25),
            27 => EqualityComparer<T26>.Default.Equals(value26, other.value26),
            _ => false,
        };

    public override bool Equals(object? obj) =>
        obj is BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26> other && Equals(other);

    public override int GetHashCode() =>
        caseIndex switch
        {
            0 => 0,
            1 => HashCode.Combine(1, EqualityComparer<T0>.Default.GetHashCode(value0!)),
            2 => HashCode.Combine(2, EqualityComparer<T1>.Default.GetHashCode(value1!)),
            3 => HashCode.Combine(3, EqualityComparer<T2>.Default.GetHashCode(value2!)),
            4 => HashCode.Combine(4, EqualityComparer<T3>.Default.GetHashCode(value3!)),
            5 => HashCode.Combine(5, EqualityComparer<T4>.Default.GetHashCode(value4!)),
            6 => HashCode.Combine(6, EqualityComparer<T5>.Default.GetHashCode(value5!)),
            7 => HashCode.Combine(7, EqualityComparer<T6>.Default.GetHashCode(value6!)),
            8 => HashCode.Combine(8, EqualityComparer<T7>.Default.GetHashCode(value7!)),
            9 => HashCode.Combine(9, EqualityComparer<T8>.Default.GetHashCode(value8!)),
            10 => HashCode.Combine(10, EqualityComparer<T9>.Default.GetHashCode(value9!)),
            11 => HashCode.Combine(11, EqualityComparer<T10>.Default.GetHashCode(value10!)),
            12 => HashCode.Combine(12, EqualityComparer<T11>.Default.GetHashCode(value11!)),
            13 => HashCode.Combine(13, EqualityComparer<T12>.Default.GetHashCode(value12!)),
            14 => HashCode.Combine(14, EqualityComparer<T13>.Default.GetHashCode(value13!)),
            15 => HashCode.Combine(15, EqualityComparer<T14>.Default.GetHashCode(value14!)),
            16 => HashCode.Combine(16, EqualityComparer<T15>.Default.GetHashCode(value15!)),
            17 => HashCode.Combine(17, EqualityComparer<T16>.Default.GetHashCode(value16!)),
            18 => HashCode.Combine(18, EqualityComparer<T17>.Default.GetHashCode(value17!)),
            19 => HashCode.Combine(19, EqualityComparer<T18>.Default.GetHashCode(value18!)),
            20 => HashCode.Combine(20, EqualityComparer<T19>.Default.GetHashCode(value19!)),
            21 => HashCode.Combine(21, EqualityComparer<T20>.Default.GetHashCode(value20!)),
            22 => HashCode.Combine(22, EqualityComparer<T21>.Default.GetHashCode(value21!)),
            23 => HashCode.Combine(23, EqualityComparer<T22>.Default.GetHashCode(value22!)),
            24 => HashCode.Combine(24, EqualityComparer<T23>.Default.GetHashCode(value23!)),
            25 => HashCode.Combine(25, EqualityComparer<T24>.Default.GetHashCode(value24!)),
            26 => HashCode.Combine(26, EqualityComparer<T25>.Default.GetHashCode(value25!)),
            27 => HashCode.Combine(27, EqualityComparer<T26>.Default.GetHashCode(value26!)),
            _ => 0,
        };

    public static bool operator ==(BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26> left, BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26> right) =>
        left.Equals(right);

    public static bool operator !=(BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26> left, BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26> right) =>
        !left.Equals(right);

    internal int ActiveCaseForCodec => caseIndex switch
    {
        1 => 0,
        2 => 1,
        3 => 2,
        4 => 3,
        5 => 4,
        6 => 5,
        7 => 6,
        8 => 7,
        9 => 8,
        10 => 9,
        11 => 10,
        12 => 11,
        13 => 12,
        14 => 13,
        15 => 14,
        16 => 15,
        17 => 16,
        18 => 17,
        19 => 18,
        20 => 19,
        21 => 20,
        22 => 21,
        23 => 22,
        24 => 23,
        25 => 24,
        26 => 25,
        27 => 26,
        _ => throw InvalidCaseForOperation(),
    };

    internal object? ValueForCodec => caseIndex switch
    {
        1 => value0,
        2 => value1,
        3 => value2,
        4 => value3,
        5 => value4,
        6 => value5,
        7 => value6,
        8 => value7,
        9 => value8,
        10 => value9,
        11 => value10,
        12 => value11,
        13 => value12,
        14 => value13,
        15 => value14,
        16 => value15,
        17 => value16,
        18 => value17,
        19 => value18,
        20 => value19,
        21 => value20,
        22 => value21,
        23 => value22,
        24 => value23,
        25 => value24,
        26 => value25,
        27 => value26,
        _ => throw InvalidCaseForOperation(),
    };

    private InvalidOperationException InvalidCase(int requested) =>
        new(
            caseIndex == 0
                ? "The BAML union is uninitialized."
                : $"The BAML union does not contain T{requested}.");

    private InvalidOperationException InvalidCaseForOperation() =>
        new("The BAML union is uninitialized.");
}

public readonly struct BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27> : IEquatable<BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27>>
{
    private readonly byte caseIndex;
    private readonly T0 value0;
    private readonly T1 value1;
    private readonly T2 value2;
    private readonly T3 value3;
    private readonly T4 value4;
    private readonly T5 value5;
    private readonly T6 value6;
    private readonly T7 value7;
    private readonly T8 value8;
    private readonly T9 value9;
    private readonly T10 value10;
    private readonly T11 value11;
    private readonly T12 value12;
    private readonly T13 value13;
    private readonly T14 value14;
    private readonly T15 value15;
    private readonly T16 value16;
    private readonly T17 value17;
    private readonly T18 value18;
    private readonly T19 value19;
    private readonly T20 value20;
    private readonly T21 value21;
    private readonly T22 value22;
    private readonly T23 value23;
    private readonly T24 value24;
    private readonly T25 value25;
    private readonly T26 value26;
    private readonly T27 value27;

    private BamlUnion(byte caseIndex, T0 value0, T1 value1, T2 value2, T3 value3, T4 value4, T5 value5, T6 value6, T7 value7, T8 value8, T9 value9, T10 value10, T11 value11, T12 value12, T13 value13, T14 value14, T15 value15, T16 value16, T17 value17, T18 value18, T19 value19, T20 value20, T21 value21, T22 value22, T23 value23, T24 value24, T25 value25, T26 value26, T27 value27)
    {
        this.caseIndex = caseIndex;
        this.value0 = value0;
        this.value1 = value1;
        this.value2 = value2;
        this.value3 = value3;
        this.value4 = value4;
        this.value5 = value5;
        this.value6 = value6;
        this.value7 = value7;
        this.value8 = value8;
        this.value9 = value9;
        this.value10 = value10;
        this.value11 = value11;
        this.value12 = value12;
        this.value13 = value13;
        this.value14 = value14;
        this.value15 = value15;
        this.value16 = value16;
        this.value17 = value17;
        this.value18 = value18;
        this.value19 = value19;
        this.value20 = value20;
        this.value21 = value21;
        this.value22 = value22;
        this.value23 = value23;
        this.value24 = value24;
        this.value25 = value25;
        this.value26 = value26;
        this.value27 = value27;
    }

    public bool IsT0 => caseIndex == 1;

    public T0 AsT0 => caseIndex == 1
        ? value0
        : throw InvalidCase(0);

    public bool IsT1 => caseIndex == 2;

    public T1 AsT1 => caseIndex == 2
        ? value1
        : throw InvalidCase(1);

    public bool IsT2 => caseIndex == 3;

    public T2 AsT2 => caseIndex == 3
        ? value2
        : throw InvalidCase(2);

    public bool IsT3 => caseIndex == 4;

    public T3 AsT3 => caseIndex == 4
        ? value3
        : throw InvalidCase(3);

    public bool IsT4 => caseIndex == 5;

    public T4 AsT4 => caseIndex == 5
        ? value4
        : throw InvalidCase(4);

    public bool IsT5 => caseIndex == 6;

    public T5 AsT5 => caseIndex == 6
        ? value5
        : throw InvalidCase(5);

    public bool IsT6 => caseIndex == 7;

    public T6 AsT6 => caseIndex == 7
        ? value6
        : throw InvalidCase(6);

    public bool IsT7 => caseIndex == 8;

    public T7 AsT7 => caseIndex == 8
        ? value7
        : throw InvalidCase(7);

    public bool IsT8 => caseIndex == 9;

    public T8 AsT8 => caseIndex == 9
        ? value8
        : throw InvalidCase(8);

    public bool IsT9 => caseIndex == 10;

    public T9 AsT9 => caseIndex == 10
        ? value9
        : throw InvalidCase(9);

    public bool IsT10 => caseIndex == 11;

    public T10 AsT10 => caseIndex == 11
        ? value10
        : throw InvalidCase(10);

    public bool IsT11 => caseIndex == 12;

    public T11 AsT11 => caseIndex == 12
        ? value11
        : throw InvalidCase(11);

    public bool IsT12 => caseIndex == 13;

    public T12 AsT12 => caseIndex == 13
        ? value12
        : throw InvalidCase(12);

    public bool IsT13 => caseIndex == 14;

    public T13 AsT13 => caseIndex == 14
        ? value13
        : throw InvalidCase(13);

    public bool IsT14 => caseIndex == 15;

    public T14 AsT14 => caseIndex == 15
        ? value14
        : throw InvalidCase(14);

    public bool IsT15 => caseIndex == 16;

    public T15 AsT15 => caseIndex == 16
        ? value15
        : throw InvalidCase(15);

    public bool IsT16 => caseIndex == 17;

    public T16 AsT16 => caseIndex == 17
        ? value16
        : throw InvalidCase(16);

    public bool IsT17 => caseIndex == 18;

    public T17 AsT17 => caseIndex == 18
        ? value17
        : throw InvalidCase(17);

    public bool IsT18 => caseIndex == 19;

    public T18 AsT18 => caseIndex == 19
        ? value18
        : throw InvalidCase(18);

    public bool IsT19 => caseIndex == 20;

    public T19 AsT19 => caseIndex == 20
        ? value19
        : throw InvalidCase(19);

    public bool IsT20 => caseIndex == 21;

    public T20 AsT20 => caseIndex == 21
        ? value20
        : throw InvalidCase(20);

    public bool IsT21 => caseIndex == 22;

    public T21 AsT21 => caseIndex == 22
        ? value21
        : throw InvalidCase(21);

    public bool IsT22 => caseIndex == 23;

    public T22 AsT22 => caseIndex == 23
        ? value22
        : throw InvalidCase(22);

    public bool IsT23 => caseIndex == 24;

    public T23 AsT23 => caseIndex == 24
        ? value23
        : throw InvalidCase(23);

    public bool IsT24 => caseIndex == 25;

    public T24 AsT24 => caseIndex == 25
        ? value24
        : throw InvalidCase(24);

    public bool IsT25 => caseIndex == 26;

    public T25 AsT25 => caseIndex == 26
        ? value25
        : throw InvalidCase(25);

    public bool IsT26 => caseIndex == 27;

    public T26 AsT26 => caseIndex == 27
        ? value26
        : throw InvalidCase(26);

    public bool IsT27 => caseIndex == 28;

    public T27 AsT27 => caseIndex == 28
        ? value27
        : throw InvalidCase(27);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27> FromT0(T0 value) =>
        new(1, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27> FromT1(T1 value) =>
        new(2, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27> FromT2(T2 value) =>
        new(3, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27> FromT3(T3 value) =>
        new(4, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27> FromT4(T4 value) =>
        new(5, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27> FromT5(T5 value) =>
        new(6, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27> FromT6(T6 value) =>
        new(7, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27> FromT7(T7 value) =>
        new(8, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27> FromT8(T8 value) =>
        new(9, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27> FromT9(T9 value) =>
        new(10, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27> FromT10(T10 value) =>
        new(11, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27> FromT11(T11 value) =>
        new(12, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27> FromT12(T12 value) =>
        new(13, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27> FromT13(T13 value) =>
        new(14, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27> FromT14(T14 value) =>
        new(15, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27> FromT15(T15 value) =>
        new(16, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27> FromT16(T16 value) =>
        new(17, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27> FromT17(T17 value) =>
        new(18, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27> FromT18(T18 value) =>
        new(19, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27> FromT19(T19 value) =>
        new(20, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27> FromT20(T20 value) =>
        new(21, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27> FromT21(T21 value) =>
        new(22, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27> FromT22(T22 value) =>
        new(23, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27> FromT23(T23 value) =>
        new(24, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27> FromT24(T24 value) =>
        new(25, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27> FromT25(T25 value) =>
        new(26, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27> FromT26(T26 value) =>
        new(27, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27> FromT27(T27 value) =>
        new(28, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value);

    public TResult Match<TResult>(
        Func<T0, TResult> onT0,
        Func<T1, TResult> onT1,
        Func<T2, TResult> onT2,
        Func<T3, TResult> onT3,
        Func<T4, TResult> onT4,
        Func<T5, TResult> onT5,
        Func<T6, TResult> onT6,
        Func<T7, TResult> onT7,
        Func<T8, TResult> onT8,
        Func<T9, TResult> onT9,
        Func<T10, TResult> onT10,
        Func<T11, TResult> onT11,
        Func<T12, TResult> onT12,
        Func<T13, TResult> onT13,
        Func<T14, TResult> onT14,
        Func<T15, TResult> onT15,
        Func<T16, TResult> onT16,
        Func<T17, TResult> onT17,
        Func<T18, TResult> onT18,
        Func<T19, TResult> onT19,
        Func<T20, TResult> onT20,
        Func<T21, TResult> onT21,
        Func<T22, TResult> onT22,
        Func<T23, TResult> onT23,
        Func<T24, TResult> onT24,
        Func<T25, TResult> onT25,
        Func<T26, TResult> onT26,
        Func<T27, TResult> onT27)
    {
        ArgumentNullException.ThrowIfNull(onT0);
        ArgumentNullException.ThrowIfNull(onT1);
        ArgumentNullException.ThrowIfNull(onT2);
        ArgumentNullException.ThrowIfNull(onT3);
        ArgumentNullException.ThrowIfNull(onT4);
        ArgumentNullException.ThrowIfNull(onT5);
        ArgumentNullException.ThrowIfNull(onT6);
        ArgumentNullException.ThrowIfNull(onT7);
        ArgumentNullException.ThrowIfNull(onT8);
        ArgumentNullException.ThrowIfNull(onT9);
        ArgumentNullException.ThrowIfNull(onT10);
        ArgumentNullException.ThrowIfNull(onT11);
        ArgumentNullException.ThrowIfNull(onT12);
        ArgumentNullException.ThrowIfNull(onT13);
        ArgumentNullException.ThrowIfNull(onT14);
        ArgumentNullException.ThrowIfNull(onT15);
        ArgumentNullException.ThrowIfNull(onT16);
        ArgumentNullException.ThrowIfNull(onT17);
        ArgumentNullException.ThrowIfNull(onT18);
        ArgumentNullException.ThrowIfNull(onT19);
        ArgumentNullException.ThrowIfNull(onT20);
        ArgumentNullException.ThrowIfNull(onT21);
        ArgumentNullException.ThrowIfNull(onT22);
        ArgumentNullException.ThrowIfNull(onT23);
        ArgumentNullException.ThrowIfNull(onT24);
        ArgumentNullException.ThrowIfNull(onT25);
        ArgumentNullException.ThrowIfNull(onT26);
        ArgumentNullException.ThrowIfNull(onT27);
        return caseIndex switch
        {
            1 => onT0(value0),
            2 => onT1(value1),
            3 => onT2(value2),
            4 => onT3(value3),
            5 => onT4(value4),
            6 => onT5(value5),
            7 => onT6(value6),
            8 => onT7(value7),
            9 => onT8(value8),
            10 => onT9(value9),
            11 => onT10(value10),
            12 => onT11(value11),
            13 => onT12(value12),
            14 => onT13(value13),
            15 => onT14(value14),
            16 => onT15(value15),
            17 => onT16(value16),
            18 => onT17(value17),
            19 => onT18(value18),
            20 => onT19(value19),
            21 => onT20(value20),
            22 => onT21(value21),
            23 => onT22(value22),
            24 => onT23(value23),
            25 => onT24(value24),
            26 => onT25(value25),
            27 => onT26(value26),
            28 => onT27(value27),
            _ => throw InvalidCaseForOperation(),
        };
    }

    public void Switch(
        Action<T0> onT0,
        Action<T1> onT1,
        Action<T2> onT2,
        Action<T3> onT3,
        Action<T4> onT4,
        Action<T5> onT5,
        Action<T6> onT6,
        Action<T7> onT7,
        Action<T8> onT8,
        Action<T9> onT9,
        Action<T10> onT10,
        Action<T11> onT11,
        Action<T12> onT12,
        Action<T13> onT13,
        Action<T14> onT14,
        Action<T15> onT15,
        Action<T16> onT16,
        Action<T17> onT17,
        Action<T18> onT18,
        Action<T19> onT19,
        Action<T20> onT20,
        Action<T21> onT21,
        Action<T22> onT22,
        Action<T23> onT23,
        Action<T24> onT24,
        Action<T25> onT25,
        Action<T26> onT26,
        Action<T27> onT27)
    {
        ArgumentNullException.ThrowIfNull(onT0);
        ArgumentNullException.ThrowIfNull(onT1);
        ArgumentNullException.ThrowIfNull(onT2);
        ArgumentNullException.ThrowIfNull(onT3);
        ArgumentNullException.ThrowIfNull(onT4);
        ArgumentNullException.ThrowIfNull(onT5);
        ArgumentNullException.ThrowIfNull(onT6);
        ArgumentNullException.ThrowIfNull(onT7);
        ArgumentNullException.ThrowIfNull(onT8);
        ArgumentNullException.ThrowIfNull(onT9);
        ArgumentNullException.ThrowIfNull(onT10);
        ArgumentNullException.ThrowIfNull(onT11);
        ArgumentNullException.ThrowIfNull(onT12);
        ArgumentNullException.ThrowIfNull(onT13);
        ArgumentNullException.ThrowIfNull(onT14);
        ArgumentNullException.ThrowIfNull(onT15);
        ArgumentNullException.ThrowIfNull(onT16);
        ArgumentNullException.ThrowIfNull(onT17);
        ArgumentNullException.ThrowIfNull(onT18);
        ArgumentNullException.ThrowIfNull(onT19);
        ArgumentNullException.ThrowIfNull(onT20);
        ArgumentNullException.ThrowIfNull(onT21);
        ArgumentNullException.ThrowIfNull(onT22);
        ArgumentNullException.ThrowIfNull(onT23);
        ArgumentNullException.ThrowIfNull(onT24);
        ArgumentNullException.ThrowIfNull(onT25);
        ArgumentNullException.ThrowIfNull(onT26);
        ArgumentNullException.ThrowIfNull(onT27);
        switch (caseIndex)
        {
            case 1:
                onT0(value0);
                return;
            case 2:
                onT1(value1);
                return;
            case 3:
                onT2(value2);
                return;
            case 4:
                onT3(value3);
                return;
            case 5:
                onT4(value4);
                return;
            case 6:
                onT5(value5);
                return;
            case 7:
                onT6(value6);
                return;
            case 8:
                onT7(value7);
                return;
            case 9:
                onT8(value8);
                return;
            case 10:
                onT9(value9);
                return;
            case 11:
                onT10(value10);
                return;
            case 12:
                onT11(value11);
                return;
            case 13:
                onT12(value12);
                return;
            case 14:
                onT13(value13);
                return;
            case 15:
                onT14(value14);
                return;
            case 16:
                onT15(value15);
                return;
            case 17:
                onT16(value16);
                return;
            case 18:
                onT17(value17);
                return;
            case 19:
                onT18(value18);
                return;
            case 20:
                onT19(value19);
                return;
            case 21:
                onT20(value20);
                return;
            case 22:
                onT21(value21);
                return;
            case 23:
                onT22(value22);
                return;
            case 24:
                onT23(value23);
                return;
            case 25:
                onT24(value24);
                return;
            case 26:
                onT25(value25);
                return;
            case 27:
                onT26(value26);
                return;
            case 28:
                onT27(value27);
                return;
            default:
                throw InvalidCaseForOperation();
        }
    }

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27>(T0 value) =>
        FromT0(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27>(T1 value) =>
        FromT1(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27>(T2 value) =>
        FromT2(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27>(T3 value) =>
        FromT3(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27>(T4 value) =>
        FromT4(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27>(T5 value) =>
        FromT5(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27>(T6 value) =>
        FromT6(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27>(T7 value) =>
        FromT7(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27>(T8 value) =>
        FromT8(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27>(T9 value) =>
        FromT9(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27>(T10 value) =>
        FromT10(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27>(T11 value) =>
        FromT11(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27>(T12 value) =>
        FromT12(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27>(T13 value) =>
        FromT13(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27>(T14 value) =>
        FromT14(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27>(T15 value) =>
        FromT15(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27>(T16 value) =>
        FromT16(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27>(T17 value) =>
        FromT17(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27>(T18 value) =>
        FromT18(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27>(T19 value) =>
        FromT19(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27>(T20 value) =>
        FromT20(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27>(T21 value) =>
        FromT21(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27>(T22 value) =>
        FromT22(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27>(T23 value) =>
        FromT23(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27>(T24 value) =>
        FromT24(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27>(T25 value) =>
        FromT25(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27>(T26 value) =>
        FromT26(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27>(T27 value) =>
        FromT27(value);

    public bool Equals(BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27> other) =>
        caseIndex == other.caseIndex
        && caseIndex switch
        {
            0 => true,
            1 => EqualityComparer<T0>.Default.Equals(value0, other.value0),
            2 => EqualityComparer<T1>.Default.Equals(value1, other.value1),
            3 => EqualityComparer<T2>.Default.Equals(value2, other.value2),
            4 => EqualityComparer<T3>.Default.Equals(value3, other.value3),
            5 => EqualityComparer<T4>.Default.Equals(value4, other.value4),
            6 => EqualityComparer<T5>.Default.Equals(value5, other.value5),
            7 => EqualityComparer<T6>.Default.Equals(value6, other.value6),
            8 => EqualityComparer<T7>.Default.Equals(value7, other.value7),
            9 => EqualityComparer<T8>.Default.Equals(value8, other.value8),
            10 => EqualityComparer<T9>.Default.Equals(value9, other.value9),
            11 => EqualityComparer<T10>.Default.Equals(value10, other.value10),
            12 => EqualityComparer<T11>.Default.Equals(value11, other.value11),
            13 => EqualityComparer<T12>.Default.Equals(value12, other.value12),
            14 => EqualityComparer<T13>.Default.Equals(value13, other.value13),
            15 => EqualityComparer<T14>.Default.Equals(value14, other.value14),
            16 => EqualityComparer<T15>.Default.Equals(value15, other.value15),
            17 => EqualityComparer<T16>.Default.Equals(value16, other.value16),
            18 => EqualityComparer<T17>.Default.Equals(value17, other.value17),
            19 => EqualityComparer<T18>.Default.Equals(value18, other.value18),
            20 => EqualityComparer<T19>.Default.Equals(value19, other.value19),
            21 => EqualityComparer<T20>.Default.Equals(value20, other.value20),
            22 => EqualityComparer<T21>.Default.Equals(value21, other.value21),
            23 => EqualityComparer<T22>.Default.Equals(value22, other.value22),
            24 => EqualityComparer<T23>.Default.Equals(value23, other.value23),
            25 => EqualityComparer<T24>.Default.Equals(value24, other.value24),
            26 => EqualityComparer<T25>.Default.Equals(value25, other.value25),
            27 => EqualityComparer<T26>.Default.Equals(value26, other.value26),
            28 => EqualityComparer<T27>.Default.Equals(value27, other.value27),
            _ => false,
        };

    public override bool Equals(object? obj) =>
        obj is BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27> other && Equals(other);

    public override int GetHashCode() =>
        caseIndex switch
        {
            0 => 0,
            1 => HashCode.Combine(1, EqualityComparer<T0>.Default.GetHashCode(value0!)),
            2 => HashCode.Combine(2, EqualityComparer<T1>.Default.GetHashCode(value1!)),
            3 => HashCode.Combine(3, EqualityComparer<T2>.Default.GetHashCode(value2!)),
            4 => HashCode.Combine(4, EqualityComparer<T3>.Default.GetHashCode(value3!)),
            5 => HashCode.Combine(5, EqualityComparer<T4>.Default.GetHashCode(value4!)),
            6 => HashCode.Combine(6, EqualityComparer<T5>.Default.GetHashCode(value5!)),
            7 => HashCode.Combine(7, EqualityComparer<T6>.Default.GetHashCode(value6!)),
            8 => HashCode.Combine(8, EqualityComparer<T7>.Default.GetHashCode(value7!)),
            9 => HashCode.Combine(9, EqualityComparer<T8>.Default.GetHashCode(value8!)),
            10 => HashCode.Combine(10, EqualityComparer<T9>.Default.GetHashCode(value9!)),
            11 => HashCode.Combine(11, EqualityComparer<T10>.Default.GetHashCode(value10!)),
            12 => HashCode.Combine(12, EqualityComparer<T11>.Default.GetHashCode(value11!)),
            13 => HashCode.Combine(13, EqualityComparer<T12>.Default.GetHashCode(value12!)),
            14 => HashCode.Combine(14, EqualityComparer<T13>.Default.GetHashCode(value13!)),
            15 => HashCode.Combine(15, EqualityComparer<T14>.Default.GetHashCode(value14!)),
            16 => HashCode.Combine(16, EqualityComparer<T15>.Default.GetHashCode(value15!)),
            17 => HashCode.Combine(17, EqualityComparer<T16>.Default.GetHashCode(value16!)),
            18 => HashCode.Combine(18, EqualityComparer<T17>.Default.GetHashCode(value17!)),
            19 => HashCode.Combine(19, EqualityComparer<T18>.Default.GetHashCode(value18!)),
            20 => HashCode.Combine(20, EqualityComparer<T19>.Default.GetHashCode(value19!)),
            21 => HashCode.Combine(21, EqualityComparer<T20>.Default.GetHashCode(value20!)),
            22 => HashCode.Combine(22, EqualityComparer<T21>.Default.GetHashCode(value21!)),
            23 => HashCode.Combine(23, EqualityComparer<T22>.Default.GetHashCode(value22!)),
            24 => HashCode.Combine(24, EqualityComparer<T23>.Default.GetHashCode(value23!)),
            25 => HashCode.Combine(25, EqualityComparer<T24>.Default.GetHashCode(value24!)),
            26 => HashCode.Combine(26, EqualityComparer<T25>.Default.GetHashCode(value25!)),
            27 => HashCode.Combine(27, EqualityComparer<T26>.Default.GetHashCode(value26!)),
            28 => HashCode.Combine(28, EqualityComparer<T27>.Default.GetHashCode(value27!)),
            _ => 0,
        };

    public static bool operator ==(BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27> left, BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27> right) =>
        left.Equals(right);

    public static bool operator !=(BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27> left, BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27> right) =>
        !left.Equals(right);

    internal int ActiveCaseForCodec => caseIndex switch
    {
        1 => 0,
        2 => 1,
        3 => 2,
        4 => 3,
        5 => 4,
        6 => 5,
        7 => 6,
        8 => 7,
        9 => 8,
        10 => 9,
        11 => 10,
        12 => 11,
        13 => 12,
        14 => 13,
        15 => 14,
        16 => 15,
        17 => 16,
        18 => 17,
        19 => 18,
        20 => 19,
        21 => 20,
        22 => 21,
        23 => 22,
        24 => 23,
        25 => 24,
        26 => 25,
        27 => 26,
        28 => 27,
        _ => throw InvalidCaseForOperation(),
    };

    internal object? ValueForCodec => caseIndex switch
    {
        1 => value0,
        2 => value1,
        3 => value2,
        4 => value3,
        5 => value4,
        6 => value5,
        7 => value6,
        8 => value7,
        9 => value8,
        10 => value9,
        11 => value10,
        12 => value11,
        13 => value12,
        14 => value13,
        15 => value14,
        16 => value15,
        17 => value16,
        18 => value17,
        19 => value18,
        20 => value19,
        21 => value20,
        22 => value21,
        23 => value22,
        24 => value23,
        25 => value24,
        26 => value25,
        27 => value26,
        28 => value27,
        _ => throw InvalidCaseForOperation(),
    };

    private InvalidOperationException InvalidCase(int requested) =>
        new(
            caseIndex == 0
                ? "The BAML union is uninitialized."
                : $"The BAML union does not contain T{requested}.");

    private InvalidOperationException InvalidCaseForOperation() =>
        new("The BAML union is uninitialized.");
}

public readonly struct BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28> : IEquatable<BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28>>
{
    private readonly byte caseIndex;
    private readonly T0 value0;
    private readonly T1 value1;
    private readonly T2 value2;
    private readonly T3 value3;
    private readonly T4 value4;
    private readonly T5 value5;
    private readonly T6 value6;
    private readonly T7 value7;
    private readonly T8 value8;
    private readonly T9 value9;
    private readonly T10 value10;
    private readonly T11 value11;
    private readonly T12 value12;
    private readonly T13 value13;
    private readonly T14 value14;
    private readonly T15 value15;
    private readonly T16 value16;
    private readonly T17 value17;
    private readonly T18 value18;
    private readonly T19 value19;
    private readonly T20 value20;
    private readonly T21 value21;
    private readonly T22 value22;
    private readonly T23 value23;
    private readonly T24 value24;
    private readonly T25 value25;
    private readonly T26 value26;
    private readonly T27 value27;
    private readonly T28 value28;

    private BamlUnion(byte caseIndex, T0 value0, T1 value1, T2 value2, T3 value3, T4 value4, T5 value5, T6 value6, T7 value7, T8 value8, T9 value9, T10 value10, T11 value11, T12 value12, T13 value13, T14 value14, T15 value15, T16 value16, T17 value17, T18 value18, T19 value19, T20 value20, T21 value21, T22 value22, T23 value23, T24 value24, T25 value25, T26 value26, T27 value27, T28 value28)
    {
        this.caseIndex = caseIndex;
        this.value0 = value0;
        this.value1 = value1;
        this.value2 = value2;
        this.value3 = value3;
        this.value4 = value4;
        this.value5 = value5;
        this.value6 = value6;
        this.value7 = value7;
        this.value8 = value8;
        this.value9 = value9;
        this.value10 = value10;
        this.value11 = value11;
        this.value12 = value12;
        this.value13 = value13;
        this.value14 = value14;
        this.value15 = value15;
        this.value16 = value16;
        this.value17 = value17;
        this.value18 = value18;
        this.value19 = value19;
        this.value20 = value20;
        this.value21 = value21;
        this.value22 = value22;
        this.value23 = value23;
        this.value24 = value24;
        this.value25 = value25;
        this.value26 = value26;
        this.value27 = value27;
        this.value28 = value28;
    }

    public bool IsT0 => caseIndex == 1;

    public T0 AsT0 => caseIndex == 1
        ? value0
        : throw InvalidCase(0);

    public bool IsT1 => caseIndex == 2;

    public T1 AsT1 => caseIndex == 2
        ? value1
        : throw InvalidCase(1);

    public bool IsT2 => caseIndex == 3;

    public T2 AsT2 => caseIndex == 3
        ? value2
        : throw InvalidCase(2);

    public bool IsT3 => caseIndex == 4;

    public T3 AsT3 => caseIndex == 4
        ? value3
        : throw InvalidCase(3);

    public bool IsT4 => caseIndex == 5;

    public T4 AsT4 => caseIndex == 5
        ? value4
        : throw InvalidCase(4);

    public bool IsT5 => caseIndex == 6;

    public T5 AsT5 => caseIndex == 6
        ? value5
        : throw InvalidCase(5);

    public bool IsT6 => caseIndex == 7;

    public T6 AsT6 => caseIndex == 7
        ? value6
        : throw InvalidCase(6);

    public bool IsT7 => caseIndex == 8;

    public T7 AsT7 => caseIndex == 8
        ? value7
        : throw InvalidCase(7);

    public bool IsT8 => caseIndex == 9;

    public T8 AsT8 => caseIndex == 9
        ? value8
        : throw InvalidCase(8);

    public bool IsT9 => caseIndex == 10;

    public T9 AsT9 => caseIndex == 10
        ? value9
        : throw InvalidCase(9);

    public bool IsT10 => caseIndex == 11;

    public T10 AsT10 => caseIndex == 11
        ? value10
        : throw InvalidCase(10);

    public bool IsT11 => caseIndex == 12;

    public T11 AsT11 => caseIndex == 12
        ? value11
        : throw InvalidCase(11);

    public bool IsT12 => caseIndex == 13;

    public T12 AsT12 => caseIndex == 13
        ? value12
        : throw InvalidCase(12);

    public bool IsT13 => caseIndex == 14;

    public T13 AsT13 => caseIndex == 14
        ? value13
        : throw InvalidCase(13);

    public bool IsT14 => caseIndex == 15;

    public T14 AsT14 => caseIndex == 15
        ? value14
        : throw InvalidCase(14);

    public bool IsT15 => caseIndex == 16;

    public T15 AsT15 => caseIndex == 16
        ? value15
        : throw InvalidCase(15);

    public bool IsT16 => caseIndex == 17;

    public T16 AsT16 => caseIndex == 17
        ? value16
        : throw InvalidCase(16);

    public bool IsT17 => caseIndex == 18;

    public T17 AsT17 => caseIndex == 18
        ? value17
        : throw InvalidCase(17);

    public bool IsT18 => caseIndex == 19;

    public T18 AsT18 => caseIndex == 19
        ? value18
        : throw InvalidCase(18);

    public bool IsT19 => caseIndex == 20;

    public T19 AsT19 => caseIndex == 20
        ? value19
        : throw InvalidCase(19);

    public bool IsT20 => caseIndex == 21;

    public T20 AsT20 => caseIndex == 21
        ? value20
        : throw InvalidCase(20);

    public bool IsT21 => caseIndex == 22;

    public T21 AsT21 => caseIndex == 22
        ? value21
        : throw InvalidCase(21);

    public bool IsT22 => caseIndex == 23;

    public T22 AsT22 => caseIndex == 23
        ? value22
        : throw InvalidCase(22);

    public bool IsT23 => caseIndex == 24;

    public T23 AsT23 => caseIndex == 24
        ? value23
        : throw InvalidCase(23);

    public bool IsT24 => caseIndex == 25;

    public T24 AsT24 => caseIndex == 25
        ? value24
        : throw InvalidCase(24);

    public bool IsT25 => caseIndex == 26;

    public T25 AsT25 => caseIndex == 26
        ? value25
        : throw InvalidCase(25);

    public bool IsT26 => caseIndex == 27;

    public T26 AsT26 => caseIndex == 27
        ? value26
        : throw InvalidCase(26);

    public bool IsT27 => caseIndex == 28;

    public T27 AsT27 => caseIndex == 28
        ? value27
        : throw InvalidCase(27);

    public bool IsT28 => caseIndex == 29;

    public T28 AsT28 => caseIndex == 29
        ? value28
        : throw InvalidCase(28);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28> FromT0(T0 value) =>
        new(1, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28> FromT1(T1 value) =>
        new(2, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28> FromT2(T2 value) =>
        new(3, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28> FromT3(T3 value) =>
        new(4, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28> FromT4(T4 value) =>
        new(5, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28> FromT5(T5 value) =>
        new(6, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28> FromT6(T6 value) =>
        new(7, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28> FromT7(T7 value) =>
        new(8, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28> FromT8(T8 value) =>
        new(9, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28> FromT9(T9 value) =>
        new(10, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28> FromT10(T10 value) =>
        new(11, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28> FromT11(T11 value) =>
        new(12, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28> FromT12(T12 value) =>
        new(13, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28> FromT13(T13 value) =>
        new(14, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28> FromT14(T14 value) =>
        new(15, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28> FromT15(T15 value) =>
        new(16, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28> FromT16(T16 value) =>
        new(17, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28> FromT17(T17 value) =>
        new(18, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28> FromT18(T18 value) =>
        new(19, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28> FromT19(T19 value) =>
        new(20, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28> FromT20(T20 value) =>
        new(21, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28> FromT21(T21 value) =>
        new(22, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28> FromT22(T22 value) =>
        new(23, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28> FromT23(T23 value) =>
        new(24, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28> FromT24(T24 value) =>
        new(25, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28> FromT25(T25 value) =>
        new(26, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28> FromT26(T26 value) =>
        new(27, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28> FromT27(T27 value) =>
        new(28, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28> FromT28(T28 value) =>
        new(29, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value);

    public TResult Match<TResult>(
        Func<T0, TResult> onT0,
        Func<T1, TResult> onT1,
        Func<T2, TResult> onT2,
        Func<T3, TResult> onT3,
        Func<T4, TResult> onT4,
        Func<T5, TResult> onT5,
        Func<T6, TResult> onT6,
        Func<T7, TResult> onT7,
        Func<T8, TResult> onT8,
        Func<T9, TResult> onT9,
        Func<T10, TResult> onT10,
        Func<T11, TResult> onT11,
        Func<T12, TResult> onT12,
        Func<T13, TResult> onT13,
        Func<T14, TResult> onT14,
        Func<T15, TResult> onT15,
        Func<T16, TResult> onT16,
        Func<T17, TResult> onT17,
        Func<T18, TResult> onT18,
        Func<T19, TResult> onT19,
        Func<T20, TResult> onT20,
        Func<T21, TResult> onT21,
        Func<T22, TResult> onT22,
        Func<T23, TResult> onT23,
        Func<T24, TResult> onT24,
        Func<T25, TResult> onT25,
        Func<T26, TResult> onT26,
        Func<T27, TResult> onT27,
        Func<T28, TResult> onT28)
    {
        ArgumentNullException.ThrowIfNull(onT0);
        ArgumentNullException.ThrowIfNull(onT1);
        ArgumentNullException.ThrowIfNull(onT2);
        ArgumentNullException.ThrowIfNull(onT3);
        ArgumentNullException.ThrowIfNull(onT4);
        ArgumentNullException.ThrowIfNull(onT5);
        ArgumentNullException.ThrowIfNull(onT6);
        ArgumentNullException.ThrowIfNull(onT7);
        ArgumentNullException.ThrowIfNull(onT8);
        ArgumentNullException.ThrowIfNull(onT9);
        ArgumentNullException.ThrowIfNull(onT10);
        ArgumentNullException.ThrowIfNull(onT11);
        ArgumentNullException.ThrowIfNull(onT12);
        ArgumentNullException.ThrowIfNull(onT13);
        ArgumentNullException.ThrowIfNull(onT14);
        ArgumentNullException.ThrowIfNull(onT15);
        ArgumentNullException.ThrowIfNull(onT16);
        ArgumentNullException.ThrowIfNull(onT17);
        ArgumentNullException.ThrowIfNull(onT18);
        ArgumentNullException.ThrowIfNull(onT19);
        ArgumentNullException.ThrowIfNull(onT20);
        ArgumentNullException.ThrowIfNull(onT21);
        ArgumentNullException.ThrowIfNull(onT22);
        ArgumentNullException.ThrowIfNull(onT23);
        ArgumentNullException.ThrowIfNull(onT24);
        ArgumentNullException.ThrowIfNull(onT25);
        ArgumentNullException.ThrowIfNull(onT26);
        ArgumentNullException.ThrowIfNull(onT27);
        ArgumentNullException.ThrowIfNull(onT28);
        return caseIndex switch
        {
            1 => onT0(value0),
            2 => onT1(value1),
            3 => onT2(value2),
            4 => onT3(value3),
            5 => onT4(value4),
            6 => onT5(value5),
            7 => onT6(value6),
            8 => onT7(value7),
            9 => onT8(value8),
            10 => onT9(value9),
            11 => onT10(value10),
            12 => onT11(value11),
            13 => onT12(value12),
            14 => onT13(value13),
            15 => onT14(value14),
            16 => onT15(value15),
            17 => onT16(value16),
            18 => onT17(value17),
            19 => onT18(value18),
            20 => onT19(value19),
            21 => onT20(value20),
            22 => onT21(value21),
            23 => onT22(value22),
            24 => onT23(value23),
            25 => onT24(value24),
            26 => onT25(value25),
            27 => onT26(value26),
            28 => onT27(value27),
            29 => onT28(value28),
            _ => throw InvalidCaseForOperation(),
        };
    }

    public void Switch(
        Action<T0> onT0,
        Action<T1> onT1,
        Action<T2> onT2,
        Action<T3> onT3,
        Action<T4> onT4,
        Action<T5> onT5,
        Action<T6> onT6,
        Action<T7> onT7,
        Action<T8> onT8,
        Action<T9> onT9,
        Action<T10> onT10,
        Action<T11> onT11,
        Action<T12> onT12,
        Action<T13> onT13,
        Action<T14> onT14,
        Action<T15> onT15,
        Action<T16> onT16,
        Action<T17> onT17,
        Action<T18> onT18,
        Action<T19> onT19,
        Action<T20> onT20,
        Action<T21> onT21,
        Action<T22> onT22,
        Action<T23> onT23,
        Action<T24> onT24,
        Action<T25> onT25,
        Action<T26> onT26,
        Action<T27> onT27,
        Action<T28> onT28)
    {
        ArgumentNullException.ThrowIfNull(onT0);
        ArgumentNullException.ThrowIfNull(onT1);
        ArgumentNullException.ThrowIfNull(onT2);
        ArgumentNullException.ThrowIfNull(onT3);
        ArgumentNullException.ThrowIfNull(onT4);
        ArgumentNullException.ThrowIfNull(onT5);
        ArgumentNullException.ThrowIfNull(onT6);
        ArgumentNullException.ThrowIfNull(onT7);
        ArgumentNullException.ThrowIfNull(onT8);
        ArgumentNullException.ThrowIfNull(onT9);
        ArgumentNullException.ThrowIfNull(onT10);
        ArgumentNullException.ThrowIfNull(onT11);
        ArgumentNullException.ThrowIfNull(onT12);
        ArgumentNullException.ThrowIfNull(onT13);
        ArgumentNullException.ThrowIfNull(onT14);
        ArgumentNullException.ThrowIfNull(onT15);
        ArgumentNullException.ThrowIfNull(onT16);
        ArgumentNullException.ThrowIfNull(onT17);
        ArgumentNullException.ThrowIfNull(onT18);
        ArgumentNullException.ThrowIfNull(onT19);
        ArgumentNullException.ThrowIfNull(onT20);
        ArgumentNullException.ThrowIfNull(onT21);
        ArgumentNullException.ThrowIfNull(onT22);
        ArgumentNullException.ThrowIfNull(onT23);
        ArgumentNullException.ThrowIfNull(onT24);
        ArgumentNullException.ThrowIfNull(onT25);
        ArgumentNullException.ThrowIfNull(onT26);
        ArgumentNullException.ThrowIfNull(onT27);
        ArgumentNullException.ThrowIfNull(onT28);
        switch (caseIndex)
        {
            case 1:
                onT0(value0);
                return;
            case 2:
                onT1(value1);
                return;
            case 3:
                onT2(value2);
                return;
            case 4:
                onT3(value3);
                return;
            case 5:
                onT4(value4);
                return;
            case 6:
                onT5(value5);
                return;
            case 7:
                onT6(value6);
                return;
            case 8:
                onT7(value7);
                return;
            case 9:
                onT8(value8);
                return;
            case 10:
                onT9(value9);
                return;
            case 11:
                onT10(value10);
                return;
            case 12:
                onT11(value11);
                return;
            case 13:
                onT12(value12);
                return;
            case 14:
                onT13(value13);
                return;
            case 15:
                onT14(value14);
                return;
            case 16:
                onT15(value15);
                return;
            case 17:
                onT16(value16);
                return;
            case 18:
                onT17(value17);
                return;
            case 19:
                onT18(value18);
                return;
            case 20:
                onT19(value19);
                return;
            case 21:
                onT20(value20);
                return;
            case 22:
                onT21(value21);
                return;
            case 23:
                onT22(value22);
                return;
            case 24:
                onT23(value23);
                return;
            case 25:
                onT24(value24);
                return;
            case 26:
                onT25(value25);
                return;
            case 27:
                onT26(value26);
                return;
            case 28:
                onT27(value27);
                return;
            case 29:
                onT28(value28);
                return;
            default:
                throw InvalidCaseForOperation();
        }
    }

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28>(T0 value) =>
        FromT0(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28>(T1 value) =>
        FromT1(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28>(T2 value) =>
        FromT2(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28>(T3 value) =>
        FromT3(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28>(T4 value) =>
        FromT4(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28>(T5 value) =>
        FromT5(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28>(T6 value) =>
        FromT6(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28>(T7 value) =>
        FromT7(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28>(T8 value) =>
        FromT8(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28>(T9 value) =>
        FromT9(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28>(T10 value) =>
        FromT10(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28>(T11 value) =>
        FromT11(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28>(T12 value) =>
        FromT12(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28>(T13 value) =>
        FromT13(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28>(T14 value) =>
        FromT14(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28>(T15 value) =>
        FromT15(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28>(T16 value) =>
        FromT16(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28>(T17 value) =>
        FromT17(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28>(T18 value) =>
        FromT18(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28>(T19 value) =>
        FromT19(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28>(T20 value) =>
        FromT20(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28>(T21 value) =>
        FromT21(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28>(T22 value) =>
        FromT22(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28>(T23 value) =>
        FromT23(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28>(T24 value) =>
        FromT24(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28>(T25 value) =>
        FromT25(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28>(T26 value) =>
        FromT26(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28>(T27 value) =>
        FromT27(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28>(T28 value) =>
        FromT28(value);

    public bool Equals(BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28> other) =>
        caseIndex == other.caseIndex
        && caseIndex switch
        {
            0 => true,
            1 => EqualityComparer<T0>.Default.Equals(value0, other.value0),
            2 => EqualityComparer<T1>.Default.Equals(value1, other.value1),
            3 => EqualityComparer<T2>.Default.Equals(value2, other.value2),
            4 => EqualityComparer<T3>.Default.Equals(value3, other.value3),
            5 => EqualityComparer<T4>.Default.Equals(value4, other.value4),
            6 => EqualityComparer<T5>.Default.Equals(value5, other.value5),
            7 => EqualityComparer<T6>.Default.Equals(value6, other.value6),
            8 => EqualityComparer<T7>.Default.Equals(value7, other.value7),
            9 => EqualityComparer<T8>.Default.Equals(value8, other.value8),
            10 => EqualityComparer<T9>.Default.Equals(value9, other.value9),
            11 => EqualityComparer<T10>.Default.Equals(value10, other.value10),
            12 => EqualityComparer<T11>.Default.Equals(value11, other.value11),
            13 => EqualityComparer<T12>.Default.Equals(value12, other.value12),
            14 => EqualityComparer<T13>.Default.Equals(value13, other.value13),
            15 => EqualityComparer<T14>.Default.Equals(value14, other.value14),
            16 => EqualityComparer<T15>.Default.Equals(value15, other.value15),
            17 => EqualityComparer<T16>.Default.Equals(value16, other.value16),
            18 => EqualityComparer<T17>.Default.Equals(value17, other.value17),
            19 => EqualityComparer<T18>.Default.Equals(value18, other.value18),
            20 => EqualityComparer<T19>.Default.Equals(value19, other.value19),
            21 => EqualityComparer<T20>.Default.Equals(value20, other.value20),
            22 => EqualityComparer<T21>.Default.Equals(value21, other.value21),
            23 => EqualityComparer<T22>.Default.Equals(value22, other.value22),
            24 => EqualityComparer<T23>.Default.Equals(value23, other.value23),
            25 => EqualityComparer<T24>.Default.Equals(value24, other.value24),
            26 => EqualityComparer<T25>.Default.Equals(value25, other.value25),
            27 => EqualityComparer<T26>.Default.Equals(value26, other.value26),
            28 => EqualityComparer<T27>.Default.Equals(value27, other.value27),
            29 => EqualityComparer<T28>.Default.Equals(value28, other.value28),
            _ => false,
        };

    public override bool Equals(object? obj) =>
        obj is BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28> other && Equals(other);

    public override int GetHashCode() =>
        caseIndex switch
        {
            0 => 0,
            1 => HashCode.Combine(1, EqualityComparer<T0>.Default.GetHashCode(value0!)),
            2 => HashCode.Combine(2, EqualityComparer<T1>.Default.GetHashCode(value1!)),
            3 => HashCode.Combine(3, EqualityComparer<T2>.Default.GetHashCode(value2!)),
            4 => HashCode.Combine(4, EqualityComparer<T3>.Default.GetHashCode(value3!)),
            5 => HashCode.Combine(5, EqualityComparer<T4>.Default.GetHashCode(value4!)),
            6 => HashCode.Combine(6, EqualityComparer<T5>.Default.GetHashCode(value5!)),
            7 => HashCode.Combine(7, EqualityComparer<T6>.Default.GetHashCode(value6!)),
            8 => HashCode.Combine(8, EqualityComparer<T7>.Default.GetHashCode(value7!)),
            9 => HashCode.Combine(9, EqualityComparer<T8>.Default.GetHashCode(value8!)),
            10 => HashCode.Combine(10, EqualityComparer<T9>.Default.GetHashCode(value9!)),
            11 => HashCode.Combine(11, EqualityComparer<T10>.Default.GetHashCode(value10!)),
            12 => HashCode.Combine(12, EqualityComparer<T11>.Default.GetHashCode(value11!)),
            13 => HashCode.Combine(13, EqualityComparer<T12>.Default.GetHashCode(value12!)),
            14 => HashCode.Combine(14, EqualityComparer<T13>.Default.GetHashCode(value13!)),
            15 => HashCode.Combine(15, EqualityComparer<T14>.Default.GetHashCode(value14!)),
            16 => HashCode.Combine(16, EqualityComparer<T15>.Default.GetHashCode(value15!)),
            17 => HashCode.Combine(17, EqualityComparer<T16>.Default.GetHashCode(value16!)),
            18 => HashCode.Combine(18, EqualityComparer<T17>.Default.GetHashCode(value17!)),
            19 => HashCode.Combine(19, EqualityComparer<T18>.Default.GetHashCode(value18!)),
            20 => HashCode.Combine(20, EqualityComparer<T19>.Default.GetHashCode(value19!)),
            21 => HashCode.Combine(21, EqualityComparer<T20>.Default.GetHashCode(value20!)),
            22 => HashCode.Combine(22, EqualityComparer<T21>.Default.GetHashCode(value21!)),
            23 => HashCode.Combine(23, EqualityComparer<T22>.Default.GetHashCode(value22!)),
            24 => HashCode.Combine(24, EqualityComparer<T23>.Default.GetHashCode(value23!)),
            25 => HashCode.Combine(25, EqualityComparer<T24>.Default.GetHashCode(value24!)),
            26 => HashCode.Combine(26, EqualityComparer<T25>.Default.GetHashCode(value25!)),
            27 => HashCode.Combine(27, EqualityComparer<T26>.Default.GetHashCode(value26!)),
            28 => HashCode.Combine(28, EqualityComparer<T27>.Default.GetHashCode(value27!)),
            29 => HashCode.Combine(29, EqualityComparer<T28>.Default.GetHashCode(value28!)),
            _ => 0,
        };

    public static bool operator ==(BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28> left, BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28> right) =>
        left.Equals(right);

    public static bool operator !=(BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28> left, BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28> right) =>
        !left.Equals(right);

    internal int ActiveCaseForCodec => caseIndex switch
    {
        1 => 0,
        2 => 1,
        3 => 2,
        4 => 3,
        5 => 4,
        6 => 5,
        7 => 6,
        8 => 7,
        9 => 8,
        10 => 9,
        11 => 10,
        12 => 11,
        13 => 12,
        14 => 13,
        15 => 14,
        16 => 15,
        17 => 16,
        18 => 17,
        19 => 18,
        20 => 19,
        21 => 20,
        22 => 21,
        23 => 22,
        24 => 23,
        25 => 24,
        26 => 25,
        27 => 26,
        28 => 27,
        29 => 28,
        _ => throw InvalidCaseForOperation(),
    };

    internal object? ValueForCodec => caseIndex switch
    {
        1 => value0,
        2 => value1,
        3 => value2,
        4 => value3,
        5 => value4,
        6 => value5,
        7 => value6,
        8 => value7,
        9 => value8,
        10 => value9,
        11 => value10,
        12 => value11,
        13 => value12,
        14 => value13,
        15 => value14,
        16 => value15,
        17 => value16,
        18 => value17,
        19 => value18,
        20 => value19,
        21 => value20,
        22 => value21,
        23 => value22,
        24 => value23,
        25 => value24,
        26 => value25,
        27 => value26,
        28 => value27,
        29 => value28,
        _ => throw InvalidCaseForOperation(),
    };

    private InvalidOperationException InvalidCase(int requested) =>
        new(
            caseIndex == 0
                ? "The BAML union is uninitialized."
                : $"The BAML union does not contain T{requested}.");

    private InvalidOperationException InvalidCaseForOperation() =>
        new("The BAML union is uninitialized.");
}

public readonly struct BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29> : IEquatable<BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29>>
{
    private readonly byte caseIndex;
    private readonly T0 value0;
    private readonly T1 value1;
    private readonly T2 value2;
    private readonly T3 value3;
    private readonly T4 value4;
    private readonly T5 value5;
    private readonly T6 value6;
    private readonly T7 value7;
    private readonly T8 value8;
    private readonly T9 value9;
    private readonly T10 value10;
    private readonly T11 value11;
    private readonly T12 value12;
    private readonly T13 value13;
    private readonly T14 value14;
    private readonly T15 value15;
    private readonly T16 value16;
    private readonly T17 value17;
    private readonly T18 value18;
    private readonly T19 value19;
    private readonly T20 value20;
    private readonly T21 value21;
    private readonly T22 value22;
    private readonly T23 value23;
    private readonly T24 value24;
    private readonly T25 value25;
    private readonly T26 value26;
    private readonly T27 value27;
    private readonly T28 value28;
    private readonly T29 value29;

    private BamlUnion(byte caseIndex, T0 value0, T1 value1, T2 value2, T3 value3, T4 value4, T5 value5, T6 value6, T7 value7, T8 value8, T9 value9, T10 value10, T11 value11, T12 value12, T13 value13, T14 value14, T15 value15, T16 value16, T17 value17, T18 value18, T19 value19, T20 value20, T21 value21, T22 value22, T23 value23, T24 value24, T25 value25, T26 value26, T27 value27, T28 value28, T29 value29)
    {
        this.caseIndex = caseIndex;
        this.value0 = value0;
        this.value1 = value1;
        this.value2 = value2;
        this.value3 = value3;
        this.value4 = value4;
        this.value5 = value5;
        this.value6 = value6;
        this.value7 = value7;
        this.value8 = value8;
        this.value9 = value9;
        this.value10 = value10;
        this.value11 = value11;
        this.value12 = value12;
        this.value13 = value13;
        this.value14 = value14;
        this.value15 = value15;
        this.value16 = value16;
        this.value17 = value17;
        this.value18 = value18;
        this.value19 = value19;
        this.value20 = value20;
        this.value21 = value21;
        this.value22 = value22;
        this.value23 = value23;
        this.value24 = value24;
        this.value25 = value25;
        this.value26 = value26;
        this.value27 = value27;
        this.value28 = value28;
        this.value29 = value29;
    }

    public bool IsT0 => caseIndex == 1;

    public T0 AsT0 => caseIndex == 1
        ? value0
        : throw InvalidCase(0);

    public bool IsT1 => caseIndex == 2;

    public T1 AsT1 => caseIndex == 2
        ? value1
        : throw InvalidCase(1);

    public bool IsT2 => caseIndex == 3;

    public T2 AsT2 => caseIndex == 3
        ? value2
        : throw InvalidCase(2);

    public bool IsT3 => caseIndex == 4;

    public T3 AsT3 => caseIndex == 4
        ? value3
        : throw InvalidCase(3);

    public bool IsT4 => caseIndex == 5;

    public T4 AsT4 => caseIndex == 5
        ? value4
        : throw InvalidCase(4);

    public bool IsT5 => caseIndex == 6;

    public T5 AsT5 => caseIndex == 6
        ? value5
        : throw InvalidCase(5);

    public bool IsT6 => caseIndex == 7;

    public T6 AsT6 => caseIndex == 7
        ? value6
        : throw InvalidCase(6);

    public bool IsT7 => caseIndex == 8;

    public T7 AsT7 => caseIndex == 8
        ? value7
        : throw InvalidCase(7);

    public bool IsT8 => caseIndex == 9;

    public T8 AsT8 => caseIndex == 9
        ? value8
        : throw InvalidCase(8);

    public bool IsT9 => caseIndex == 10;

    public T9 AsT9 => caseIndex == 10
        ? value9
        : throw InvalidCase(9);

    public bool IsT10 => caseIndex == 11;

    public T10 AsT10 => caseIndex == 11
        ? value10
        : throw InvalidCase(10);

    public bool IsT11 => caseIndex == 12;

    public T11 AsT11 => caseIndex == 12
        ? value11
        : throw InvalidCase(11);

    public bool IsT12 => caseIndex == 13;

    public T12 AsT12 => caseIndex == 13
        ? value12
        : throw InvalidCase(12);

    public bool IsT13 => caseIndex == 14;

    public T13 AsT13 => caseIndex == 14
        ? value13
        : throw InvalidCase(13);

    public bool IsT14 => caseIndex == 15;

    public T14 AsT14 => caseIndex == 15
        ? value14
        : throw InvalidCase(14);

    public bool IsT15 => caseIndex == 16;

    public T15 AsT15 => caseIndex == 16
        ? value15
        : throw InvalidCase(15);

    public bool IsT16 => caseIndex == 17;

    public T16 AsT16 => caseIndex == 17
        ? value16
        : throw InvalidCase(16);

    public bool IsT17 => caseIndex == 18;

    public T17 AsT17 => caseIndex == 18
        ? value17
        : throw InvalidCase(17);

    public bool IsT18 => caseIndex == 19;

    public T18 AsT18 => caseIndex == 19
        ? value18
        : throw InvalidCase(18);

    public bool IsT19 => caseIndex == 20;

    public T19 AsT19 => caseIndex == 20
        ? value19
        : throw InvalidCase(19);

    public bool IsT20 => caseIndex == 21;

    public T20 AsT20 => caseIndex == 21
        ? value20
        : throw InvalidCase(20);

    public bool IsT21 => caseIndex == 22;

    public T21 AsT21 => caseIndex == 22
        ? value21
        : throw InvalidCase(21);

    public bool IsT22 => caseIndex == 23;

    public T22 AsT22 => caseIndex == 23
        ? value22
        : throw InvalidCase(22);

    public bool IsT23 => caseIndex == 24;

    public T23 AsT23 => caseIndex == 24
        ? value23
        : throw InvalidCase(23);

    public bool IsT24 => caseIndex == 25;

    public T24 AsT24 => caseIndex == 25
        ? value24
        : throw InvalidCase(24);

    public bool IsT25 => caseIndex == 26;

    public T25 AsT25 => caseIndex == 26
        ? value25
        : throw InvalidCase(25);

    public bool IsT26 => caseIndex == 27;

    public T26 AsT26 => caseIndex == 27
        ? value26
        : throw InvalidCase(26);

    public bool IsT27 => caseIndex == 28;

    public T27 AsT27 => caseIndex == 28
        ? value27
        : throw InvalidCase(27);

    public bool IsT28 => caseIndex == 29;

    public T28 AsT28 => caseIndex == 29
        ? value28
        : throw InvalidCase(28);

    public bool IsT29 => caseIndex == 30;

    public T29 AsT29 => caseIndex == 30
        ? value29
        : throw InvalidCase(29);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29> FromT0(T0 value) =>
        new(1, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29> FromT1(T1 value) =>
        new(2, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29> FromT2(T2 value) =>
        new(3, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29> FromT3(T3 value) =>
        new(4, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29> FromT4(T4 value) =>
        new(5, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29> FromT5(T5 value) =>
        new(6, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29> FromT6(T6 value) =>
        new(7, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29> FromT7(T7 value) =>
        new(8, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29> FromT8(T8 value) =>
        new(9, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29> FromT9(T9 value) =>
        new(10, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29> FromT10(T10 value) =>
        new(11, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29> FromT11(T11 value) =>
        new(12, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29> FromT12(T12 value) =>
        new(13, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29> FromT13(T13 value) =>
        new(14, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29> FromT14(T14 value) =>
        new(15, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29> FromT15(T15 value) =>
        new(16, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29> FromT16(T16 value) =>
        new(17, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29> FromT17(T17 value) =>
        new(18, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29> FromT18(T18 value) =>
        new(19, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29> FromT19(T19 value) =>
        new(20, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29> FromT20(T20 value) =>
        new(21, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29> FromT21(T21 value) =>
        new(22, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29> FromT22(T22 value) =>
        new(23, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29> FromT23(T23 value) =>
        new(24, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29> FromT24(T24 value) =>
        new(25, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29> FromT25(T25 value) =>
        new(26, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29> FromT26(T26 value) =>
        new(27, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29> FromT27(T27 value) =>
        new(28, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29> FromT28(T28 value) =>
        new(29, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29> FromT29(T29 value) =>
        new(30, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value);

    public TResult Match<TResult>(
        Func<T0, TResult> onT0,
        Func<T1, TResult> onT1,
        Func<T2, TResult> onT2,
        Func<T3, TResult> onT3,
        Func<T4, TResult> onT4,
        Func<T5, TResult> onT5,
        Func<T6, TResult> onT6,
        Func<T7, TResult> onT7,
        Func<T8, TResult> onT8,
        Func<T9, TResult> onT9,
        Func<T10, TResult> onT10,
        Func<T11, TResult> onT11,
        Func<T12, TResult> onT12,
        Func<T13, TResult> onT13,
        Func<T14, TResult> onT14,
        Func<T15, TResult> onT15,
        Func<T16, TResult> onT16,
        Func<T17, TResult> onT17,
        Func<T18, TResult> onT18,
        Func<T19, TResult> onT19,
        Func<T20, TResult> onT20,
        Func<T21, TResult> onT21,
        Func<T22, TResult> onT22,
        Func<T23, TResult> onT23,
        Func<T24, TResult> onT24,
        Func<T25, TResult> onT25,
        Func<T26, TResult> onT26,
        Func<T27, TResult> onT27,
        Func<T28, TResult> onT28,
        Func<T29, TResult> onT29)
    {
        ArgumentNullException.ThrowIfNull(onT0);
        ArgumentNullException.ThrowIfNull(onT1);
        ArgumentNullException.ThrowIfNull(onT2);
        ArgumentNullException.ThrowIfNull(onT3);
        ArgumentNullException.ThrowIfNull(onT4);
        ArgumentNullException.ThrowIfNull(onT5);
        ArgumentNullException.ThrowIfNull(onT6);
        ArgumentNullException.ThrowIfNull(onT7);
        ArgumentNullException.ThrowIfNull(onT8);
        ArgumentNullException.ThrowIfNull(onT9);
        ArgumentNullException.ThrowIfNull(onT10);
        ArgumentNullException.ThrowIfNull(onT11);
        ArgumentNullException.ThrowIfNull(onT12);
        ArgumentNullException.ThrowIfNull(onT13);
        ArgumentNullException.ThrowIfNull(onT14);
        ArgumentNullException.ThrowIfNull(onT15);
        ArgumentNullException.ThrowIfNull(onT16);
        ArgumentNullException.ThrowIfNull(onT17);
        ArgumentNullException.ThrowIfNull(onT18);
        ArgumentNullException.ThrowIfNull(onT19);
        ArgumentNullException.ThrowIfNull(onT20);
        ArgumentNullException.ThrowIfNull(onT21);
        ArgumentNullException.ThrowIfNull(onT22);
        ArgumentNullException.ThrowIfNull(onT23);
        ArgumentNullException.ThrowIfNull(onT24);
        ArgumentNullException.ThrowIfNull(onT25);
        ArgumentNullException.ThrowIfNull(onT26);
        ArgumentNullException.ThrowIfNull(onT27);
        ArgumentNullException.ThrowIfNull(onT28);
        ArgumentNullException.ThrowIfNull(onT29);
        return caseIndex switch
        {
            1 => onT0(value0),
            2 => onT1(value1),
            3 => onT2(value2),
            4 => onT3(value3),
            5 => onT4(value4),
            6 => onT5(value5),
            7 => onT6(value6),
            8 => onT7(value7),
            9 => onT8(value8),
            10 => onT9(value9),
            11 => onT10(value10),
            12 => onT11(value11),
            13 => onT12(value12),
            14 => onT13(value13),
            15 => onT14(value14),
            16 => onT15(value15),
            17 => onT16(value16),
            18 => onT17(value17),
            19 => onT18(value18),
            20 => onT19(value19),
            21 => onT20(value20),
            22 => onT21(value21),
            23 => onT22(value22),
            24 => onT23(value23),
            25 => onT24(value24),
            26 => onT25(value25),
            27 => onT26(value26),
            28 => onT27(value27),
            29 => onT28(value28),
            30 => onT29(value29),
            _ => throw InvalidCaseForOperation(),
        };
    }

    public void Switch(
        Action<T0> onT0,
        Action<T1> onT1,
        Action<T2> onT2,
        Action<T3> onT3,
        Action<T4> onT4,
        Action<T5> onT5,
        Action<T6> onT6,
        Action<T7> onT7,
        Action<T8> onT8,
        Action<T9> onT9,
        Action<T10> onT10,
        Action<T11> onT11,
        Action<T12> onT12,
        Action<T13> onT13,
        Action<T14> onT14,
        Action<T15> onT15,
        Action<T16> onT16,
        Action<T17> onT17,
        Action<T18> onT18,
        Action<T19> onT19,
        Action<T20> onT20,
        Action<T21> onT21,
        Action<T22> onT22,
        Action<T23> onT23,
        Action<T24> onT24,
        Action<T25> onT25,
        Action<T26> onT26,
        Action<T27> onT27,
        Action<T28> onT28,
        Action<T29> onT29)
    {
        ArgumentNullException.ThrowIfNull(onT0);
        ArgumentNullException.ThrowIfNull(onT1);
        ArgumentNullException.ThrowIfNull(onT2);
        ArgumentNullException.ThrowIfNull(onT3);
        ArgumentNullException.ThrowIfNull(onT4);
        ArgumentNullException.ThrowIfNull(onT5);
        ArgumentNullException.ThrowIfNull(onT6);
        ArgumentNullException.ThrowIfNull(onT7);
        ArgumentNullException.ThrowIfNull(onT8);
        ArgumentNullException.ThrowIfNull(onT9);
        ArgumentNullException.ThrowIfNull(onT10);
        ArgumentNullException.ThrowIfNull(onT11);
        ArgumentNullException.ThrowIfNull(onT12);
        ArgumentNullException.ThrowIfNull(onT13);
        ArgumentNullException.ThrowIfNull(onT14);
        ArgumentNullException.ThrowIfNull(onT15);
        ArgumentNullException.ThrowIfNull(onT16);
        ArgumentNullException.ThrowIfNull(onT17);
        ArgumentNullException.ThrowIfNull(onT18);
        ArgumentNullException.ThrowIfNull(onT19);
        ArgumentNullException.ThrowIfNull(onT20);
        ArgumentNullException.ThrowIfNull(onT21);
        ArgumentNullException.ThrowIfNull(onT22);
        ArgumentNullException.ThrowIfNull(onT23);
        ArgumentNullException.ThrowIfNull(onT24);
        ArgumentNullException.ThrowIfNull(onT25);
        ArgumentNullException.ThrowIfNull(onT26);
        ArgumentNullException.ThrowIfNull(onT27);
        ArgumentNullException.ThrowIfNull(onT28);
        ArgumentNullException.ThrowIfNull(onT29);
        switch (caseIndex)
        {
            case 1:
                onT0(value0);
                return;
            case 2:
                onT1(value1);
                return;
            case 3:
                onT2(value2);
                return;
            case 4:
                onT3(value3);
                return;
            case 5:
                onT4(value4);
                return;
            case 6:
                onT5(value5);
                return;
            case 7:
                onT6(value6);
                return;
            case 8:
                onT7(value7);
                return;
            case 9:
                onT8(value8);
                return;
            case 10:
                onT9(value9);
                return;
            case 11:
                onT10(value10);
                return;
            case 12:
                onT11(value11);
                return;
            case 13:
                onT12(value12);
                return;
            case 14:
                onT13(value13);
                return;
            case 15:
                onT14(value14);
                return;
            case 16:
                onT15(value15);
                return;
            case 17:
                onT16(value16);
                return;
            case 18:
                onT17(value17);
                return;
            case 19:
                onT18(value18);
                return;
            case 20:
                onT19(value19);
                return;
            case 21:
                onT20(value20);
                return;
            case 22:
                onT21(value21);
                return;
            case 23:
                onT22(value22);
                return;
            case 24:
                onT23(value23);
                return;
            case 25:
                onT24(value24);
                return;
            case 26:
                onT25(value25);
                return;
            case 27:
                onT26(value26);
                return;
            case 28:
                onT27(value27);
                return;
            case 29:
                onT28(value28);
                return;
            case 30:
                onT29(value29);
                return;
            default:
                throw InvalidCaseForOperation();
        }
    }

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29>(T0 value) =>
        FromT0(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29>(T1 value) =>
        FromT1(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29>(T2 value) =>
        FromT2(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29>(T3 value) =>
        FromT3(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29>(T4 value) =>
        FromT4(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29>(T5 value) =>
        FromT5(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29>(T6 value) =>
        FromT6(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29>(T7 value) =>
        FromT7(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29>(T8 value) =>
        FromT8(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29>(T9 value) =>
        FromT9(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29>(T10 value) =>
        FromT10(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29>(T11 value) =>
        FromT11(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29>(T12 value) =>
        FromT12(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29>(T13 value) =>
        FromT13(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29>(T14 value) =>
        FromT14(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29>(T15 value) =>
        FromT15(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29>(T16 value) =>
        FromT16(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29>(T17 value) =>
        FromT17(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29>(T18 value) =>
        FromT18(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29>(T19 value) =>
        FromT19(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29>(T20 value) =>
        FromT20(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29>(T21 value) =>
        FromT21(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29>(T22 value) =>
        FromT22(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29>(T23 value) =>
        FromT23(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29>(T24 value) =>
        FromT24(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29>(T25 value) =>
        FromT25(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29>(T26 value) =>
        FromT26(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29>(T27 value) =>
        FromT27(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29>(T28 value) =>
        FromT28(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29>(T29 value) =>
        FromT29(value);

    public bool Equals(BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29> other) =>
        caseIndex == other.caseIndex
        && caseIndex switch
        {
            0 => true,
            1 => EqualityComparer<T0>.Default.Equals(value0, other.value0),
            2 => EqualityComparer<T1>.Default.Equals(value1, other.value1),
            3 => EqualityComparer<T2>.Default.Equals(value2, other.value2),
            4 => EqualityComparer<T3>.Default.Equals(value3, other.value3),
            5 => EqualityComparer<T4>.Default.Equals(value4, other.value4),
            6 => EqualityComparer<T5>.Default.Equals(value5, other.value5),
            7 => EqualityComparer<T6>.Default.Equals(value6, other.value6),
            8 => EqualityComparer<T7>.Default.Equals(value7, other.value7),
            9 => EqualityComparer<T8>.Default.Equals(value8, other.value8),
            10 => EqualityComparer<T9>.Default.Equals(value9, other.value9),
            11 => EqualityComparer<T10>.Default.Equals(value10, other.value10),
            12 => EqualityComparer<T11>.Default.Equals(value11, other.value11),
            13 => EqualityComparer<T12>.Default.Equals(value12, other.value12),
            14 => EqualityComparer<T13>.Default.Equals(value13, other.value13),
            15 => EqualityComparer<T14>.Default.Equals(value14, other.value14),
            16 => EqualityComparer<T15>.Default.Equals(value15, other.value15),
            17 => EqualityComparer<T16>.Default.Equals(value16, other.value16),
            18 => EqualityComparer<T17>.Default.Equals(value17, other.value17),
            19 => EqualityComparer<T18>.Default.Equals(value18, other.value18),
            20 => EqualityComparer<T19>.Default.Equals(value19, other.value19),
            21 => EqualityComparer<T20>.Default.Equals(value20, other.value20),
            22 => EqualityComparer<T21>.Default.Equals(value21, other.value21),
            23 => EqualityComparer<T22>.Default.Equals(value22, other.value22),
            24 => EqualityComparer<T23>.Default.Equals(value23, other.value23),
            25 => EqualityComparer<T24>.Default.Equals(value24, other.value24),
            26 => EqualityComparer<T25>.Default.Equals(value25, other.value25),
            27 => EqualityComparer<T26>.Default.Equals(value26, other.value26),
            28 => EqualityComparer<T27>.Default.Equals(value27, other.value27),
            29 => EqualityComparer<T28>.Default.Equals(value28, other.value28),
            30 => EqualityComparer<T29>.Default.Equals(value29, other.value29),
            _ => false,
        };

    public override bool Equals(object? obj) =>
        obj is BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29> other && Equals(other);

    public override int GetHashCode() =>
        caseIndex switch
        {
            0 => 0,
            1 => HashCode.Combine(1, EqualityComparer<T0>.Default.GetHashCode(value0!)),
            2 => HashCode.Combine(2, EqualityComparer<T1>.Default.GetHashCode(value1!)),
            3 => HashCode.Combine(3, EqualityComparer<T2>.Default.GetHashCode(value2!)),
            4 => HashCode.Combine(4, EqualityComparer<T3>.Default.GetHashCode(value3!)),
            5 => HashCode.Combine(5, EqualityComparer<T4>.Default.GetHashCode(value4!)),
            6 => HashCode.Combine(6, EqualityComparer<T5>.Default.GetHashCode(value5!)),
            7 => HashCode.Combine(7, EqualityComparer<T6>.Default.GetHashCode(value6!)),
            8 => HashCode.Combine(8, EqualityComparer<T7>.Default.GetHashCode(value7!)),
            9 => HashCode.Combine(9, EqualityComparer<T8>.Default.GetHashCode(value8!)),
            10 => HashCode.Combine(10, EqualityComparer<T9>.Default.GetHashCode(value9!)),
            11 => HashCode.Combine(11, EqualityComparer<T10>.Default.GetHashCode(value10!)),
            12 => HashCode.Combine(12, EqualityComparer<T11>.Default.GetHashCode(value11!)),
            13 => HashCode.Combine(13, EqualityComparer<T12>.Default.GetHashCode(value12!)),
            14 => HashCode.Combine(14, EqualityComparer<T13>.Default.GetHashCode(value13!)),
            15 => HashCode.Combine(15, EqualityComparer<T14>.Default.GetHashCode(value14!)),
            16 => HashCode.Combine(16, EqualityComparer<T15>.Default.GetHashCode(value15!)),
            17 => HashCode.Combine(17, EqualityComparer<T16>.Default.GetHashCode(value16!)),
            18 => HashCode.Combine(18, EqualityComparer<T17>.Default.GetHashCode(value17!)),
            19 => HashCode.Combine(19, EqualityComparer<T18>.Default.GetHashCode(value18!)),
            20 => HashCode.Combine(20, EqualityComparer<T19>.Default.GetHashCode(value19!)),
            21 => HashCode.Combine(21, EqualityComparer<T20>.Default.GetHashCode(value20!)),
            22 => HashCode.Combine(22, EqualityComparer<T21>.Default.GetHashCode(value21!)),
            23 => HashCode.Combine(23, EqualityComparer<T22>.Default.GetHashCode(value22!)),
            24 => HashCode.Combine(24, EqualityComparer<T23>.Default.GetHashCode(value23!)),
            25 => HashCode.Combine(25, EqualityComparer<T24>.Default.GetHashCode(value24!)),
            26 => HashCode.Combine(26, EqualityComparer<T25>.Default.GetHashCode(value25!)),
            27 => HashCode.Combine(27, EqualityComparer<T26>.Default.GetHashCode(value26!)),
            28 => HashCode.Combine(28, EqualityComparer<T27>.Default.GetHashCode(value27!)),
            29 => HashCode.Combine(29, EqualityComparer<T28>.Default.GetHashCode(value28!)),
            30 => HashCode.Combine(30, EqualityComparer<T29>.Default.GetHashCode(value29!)),
            _ => 0,
        };

    public static bool operator ==(BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29> left, BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29> right) =>
        left.Equals(right);

    public static bool operator !=(BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29> left, BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29> right) =>
        !left.Equals(right);

    internal int ActiveCaseForCodec => caseIndex switch
    {
        1 => 0,
        2 => 1,
        3 => 2,
        4 => 3,
        5 => 4,
        6 => 5,
        7 => 6,
        8 => 7,
        9 => 8,
        10 => 9,
        11 => 10,
        12 => 11,
        13 => 12,
        14 => 13,
        15 => 14,
        16 => 15,
        17 => 16,
        18 => 17,
        19 => 18,
        20 => 19,
        21 => 20,
        22 => 21,
        23 => 22,
        24 => 23,
        25 => 24,
        26 => 25,
        27 => 26,
        28 => 27,
        29 => 28,
        30 => 29,
        _ => throw InvalidCaseForOperation(),
    };

    internal object? ValueForCodec => caseIndex switch
    {
        1 => value0,
        2 => value1,
        3 => value2,
        4 => value3,
        5 => value4,
        6 => value5,
        7 => value6,
        8 => value7,
        9 => value8,
        10 => value9,
        11 => value10,
        12 => value11,
        13 => value12,
        14 => value13,
        15 => value14,
        16 => value15,
        17 => value16,
        18 => value17,
        19 => value18,
        20 => value19,
        21 => value20,
        22 => value21,
        23 => value22,
        24 => value23,
        25 => value24,
        26 => value25,
        27 => value26,
        28 => value27,
        29 => value28,
        30 => value29,
        _ => throw InvalidCaseForOperation(),
    };

    private InvalidOperationException InvalidCase(int requested) =>
        new(
            caseIndex == 0
                ? "The BAML union is uninitialized."
                : $"The BAML union does not contain T{requested}.");

    private InvalidOperationException InvalidCaseForOperation() =>
        new("The BAML union is uninitialized.");
}

public readonly struct BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30> : IEquatable<BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30>>
{
    private readonly byte caseIndex;
    private readonly T0 value0;
    private readonly T1 value1;
    private readonly T2 value2;
    private readonly T3 value3;
    private readonly T4 value4;
    private readonly T5 value5;
    private readonly T6 value6;
    private readonly T7 value7;
    private readonly T8 value8;
    private readonly T9 value9;
    private readonly T10 value10;
    private readonly T11 value11;
    private readonly T12 value12;
    private readonly T13 value13;
    private readonly T14 value14;
    private readonly T15 value15;
    private readonly T16 value16;
    private readonly T17 value17;
    private readonly T18 value18;
    private readonly T19 value19;
    private readonly T20 value20;
    private readonly T21 value21;
    private readonly T22 value22;
    private readonly T23 value23;
    private readonly T24 value24;
    private readonly T25 value25;
    private readonly T26 value26;
    private readonly T27 value27;
    private readonly T28 value28;
    private readonly T29 value29;
    private readonly T30 value30;

    private BamlUnion(byte caseIndex, T0 value0, T1 value1, T2 value2, T3 value3, T4 value4, T5 value5, T6 value6, T7 value7, T8 value8, T9 value9, T10 value10, T11 value11, T12 value12, T13 value13, T14 value14, T15 value15, T16 value16, T17 value17, T18 value18, T19 value19, T20 value20, T21 value21, T22 value22, T23 value23, T24 value24, T25 value25, T26 value26, T27 value27, T28 value28, T29 value29, T30 value30)
    {
        this.caseIndex = caseIndex;
        this.value0 = value0;
        this.value1 = value1;
        this.value2 = value2;
        this.value3 = value3;
        this.value4 = value4;
        this.value5 = value5;
        this.value6 = value6;
        this.value7 = value7;
        this.value8 = value8;
        this.value9 = value9;
        this.value10 = value10;
        this.value11 = value11;
        this.value12 = value12;
        this.value13 = value13;
        this.value14 = value14;
        this.value15 = value15;
        this.value16 = value16;
        this.value17 = value17;
        this.value18 = value18;
        this.value19 = value19;
        this.value20 = value20;
        this.value21 = value21;
        this.value22 = value22;
        this.value23 = value23;
        this.value24 = value24;
        this.value25 = value25;
        this.value26 = value26;
        this.value27 = value27;
        this.value28 = value28;
        this.value29 = value29;
        this.value30 = value30;
    }

    public bool IsT0 => caseIndex == 1;

    public T0 AsT0 => caseIndex == 1
        ? value0
        : throw InvalidCase(0);

    public bool IsT1 => caseIndex == 2;

    public T1 AsT1 => caseIndex == 2
        ? value1
        : throw InvalidCase(1);

    public bool IsT2 => caseIndex == 3;

    public T2 AsT2 => caseIndex == 3
        ? value2
        : throw InvalidCase(2);

    public bool IsT3 => caseIndex == 4;

    public T3 AsT3 => caseIndex == 4
        ? value3
        : throw InvalidCase(3);

    public bool IsT4 => caseIndex == 5;

    public T4 AsT4 => caseIndex == 5
        ? value4
        : throw InvalidCase(4);

    public bool IsT5 => caseIndex == 6;

    public T5 AsT5 => caseIndex == 6
        ? value5
        : throw InvalidCase(5);

    public bool IsT6 => caseIndex == 7;

    public T6 AsT6 => caseIndex == 7
        ? value6
        : throw InvalidCase(6);

    public bool IsT7 => caseIndex == 8;

    public T7 AsT7 => caseIndex == 8
        ? value7
        : throw InvalidCase(7);

    public bool IsT8 => caseIndex == 9;

    public T8 AsT8 => caseIndex == 9
        ? value8
        : throw InvalidCase(8);

    public bool IsT9 => caseIndex == 10;

    public T9 AsT9 => caseIndex == 10
        ? value9
        : throw InvalidCase(9);

    public bool IsT10 => caseIndex == 11;

    public T10 AsT10 => caseIndex == 11
        ? value10
        : throw InvalidCase(10);

    public bool IsT11 => caseIndex == 12;

    public T11 AsT11 => caseIndex == 12
        ? value11
        : throw InvalidCase(11);

    public bool IsT12 => caseIndex == 13;

    public T12 AsT12 => caseIndex == 13
        ? value12
        : throw InvalidCase(12);

    public bool IsT13 => caseIndex == 14;

    public T13 AsT13 => caseIndex == 14
        ? value13
        : throw InvalidCase(13);

    public bool IsT14 => caseIndex == 15;

    public T14 AsT14 => caseIndex == 15
        ? value14
        : throw InvalidCase(14);

    public bool IsT15 => caseIndex == 16;

    public T15 AsT15 => caseIndex == 16
        ? value15
        : throw InvalidCase(15);

    public bool IsT16 => caseIndex == 17;

    public T16 AsT16 => caseIndex == 17
        ? value16
        : throw InvalidCase(16);

    public bool IsT17 => caseIndex == 18;

    public T17 AsT17 => caseIndex == 18
        ? value17
        : throw InvalidCase(17);

    public bool IsT18 => caseIndex == 19;

    public T18 AsT18 => caseIndex == 19
        ? value18
        : throw InvalidCase(18);

    public bool IsT19 => caseIndex == 20;

    public T19 AsT19 => caseIndex == 20
        ? value19
        : throw InvalidCase(19);

    public bool IsT20 => caseIndex == 21;

    public T20 AsT20 => caseIndex == 21
        ? value20
        : throw InvalidCase(20);

    public bool IsT21 => caseIndex == 22;

    public T21 AsT21 => caseIndex == 22
        ? value21
        : throw InvalidCase(21);

    public bool IsT22 => caseIndex == 23;

    public T22 AsT22 => caseIndex == 23
        ? value22
        : throw InvalidCase(22);

    public bool IsT23 => caseIndex == 24;

    public T23 AsT23 => caseIndex == 24
        ? value23
        : throw InvalidCase(23);

    public bool IsT24 => caseIndex == 25;

    public T24 AsT24 => caseIndex == 25
        ? value24
        : throw InvalidCase(24);

    public bool IsT25 => caseIndex == 26;

    public T25 AsT25 => caseIndex == 26
        ? value25
        : throw InvalidCase(25);

    public bool IsT26 => caseIndex == 27;

    public T26 AsT26 => caseIndex == 27
        ? value26
        : throw InvalidCase(26);

    public bool IsT27 => caseIndex == 28;

    public T27 AsT27 => caseIndex == 28
        ? value27
        : throw InvalidCase(27);

    public bool IsT28 => caseIndex == 29;

    public T28 AsT28 => caseIndex == 29
        ? value28
        : throw InvalidCase(28);

    public bool IsT29 => caseIndex == 30;

    public T29 AsT29 => caseIndex == 30
        ? value29
        : throw InvalidCase(29);

    public bool IsT30 => caseIndex == 31;

    public T30 AsT30 => caseIndex == 31
        ? value30
        : throw InvalidCase(30);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30> FromT0(T0 value) =>
        new(1, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30> FromT1(T1 value) =>
        new(2, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30> FromT2(T2 value) =>
        new(3, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30> FromT3(T3 value) =>
        new(4, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30> FromT4(T4 value) =>
        new(5, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30> FromT5(T5 value) =>
        new(6, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30> FromT6(T6 value) =>
        new(7, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30> FromT7(T7 value) =>
        new(8, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30> FromT8(T8 value) =>
        new(9, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30> FromT9(T9 value) =>
        new(10, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30> FromT10(T10 value) =>
        new(11, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30> FromT11(T11 value) =>
        new(12, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30> FromT12(T12 value) =>
        new(13, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30> FromT13(T13 value) =>
        new(14, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30> FromT14(T14 value) =>
        new(15, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30> FromT15(T15 value) =>
        new(16, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30> FromT16(T16 value) =>
        new(17, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30> FromT17(T17 value) =>
        new(18, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30> FromT18(T18 value) =>
        new(19, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30> FromT19(T19 value) =>
        new(20, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30> FromT20(T20 value) =>
        new(21, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30> FromT21(T21 value) =>
        new(22, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30> FromT22(T22 value) =>
        new(23, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30> FromT23(T23 value) =>
        new(24, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30> FromT24(T24 value) =>
        new(25, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30> FromT25(T25 value) =>
        new(26, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30> FromT26(T26 value) =>
        new(27, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30> FromT27(T27 value) =>
        new(28, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30> FromT28(T28 value) =>
        new(29, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30> FromT29(T29 value) =>
        new(30, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30> FromT30(T30 value) =>
        new(31, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value);

    public TResult Match<TResult>(
        Func<T0, TResult> onT0,
        Func<T1, TResult> onT1,
        Func<T2, TResult> onT2,
        Func<T3, TResult> onT3,
        Func<T4, TResult> onT4,
        Func<T5, TResult> onT5,
        Func<T6, TResult> onT6,
        Func<T7, TResult> onT7,
        Func<T8, TResult> onT8,
        Func<T9, TResult> onT9,
        Func<T10, TResult> onT10,
        Func<T11, TResult> onT11,
        Func<T12, TResult> onT12,
        Func<T13, TResult> onT13,
        Func<T14, TResult> onT14,
        Func<T15, TResult> onT15,
        Func<T16, TResult> onT16,
        Func<T17, TResult> onT17,
        Func<T18, TResult> onT18,
        Func<T19, TResult> onT19,
        Func<T20, TResult> onT20,
        Func<T21, TResult> onT21,
        Func<T22, TResult> onT22,
        Func<T23, TResult> onT23,
        Func<T24, TResult> onT24,
        Func<T25, TResult> onT25,
        Func<T26, TResult> onT26,
        Func<T27, TResult> onT27,
        Func<T28, TResult> onT28,
        Func<T29, TResult> onT29,
        Func<T30, TResult> onT30)
    {
        ArgumentNullException.ThrowIfNull(onT0);
        ArgumentNullException.ThrowIfNull(onT1);
        ArgumentNullException.ThrowIfNull(onT2);
        ArgumentNullException.ThrowIfNull(onT3);
        ArgumentNullException.ThrowIfNull(onT4);
        ArgumentNullException.ThrowIfNull(onT5);
        ArgumentNullException.ThrowIfNull(onT6);
        ArgumentNullException.ThrowIfNull(onT7);
        ArgumentNullException.ThrowIfNull(onT8);
        ArgumentNullException.ThrowIfNull(onT9);
        ArgumentNullException.ThrowIfNull(onT10);
        ArgumentNullException.ThrowIfNull(onT11);
        ArgumentNullException.ThrowIfNull(onT12);
        ArgumentNullException.ThrowIfNull(onT13);
        ArgumentNullException.ThrowIfNull(onT14);
        ArgumentNullException.ThrowIfNull(onT15);
        ArgumentNullException.ThrowIfNull(onT16);
        ArgumentNullException.ThrowIfNull(onT17);
        ArgumentNullException.ThrowIfNull(onT18);
        ArgumentNullException.ThrowIfNull(onT19);
        ArgumentNullException.ThrowIfNull(onT20);
        ArgumentNullException.ThrowIfNull(onT21);
        ArgumentNullException.ThrowIfNull(onT22);
        ArgumentNullException.ThrowIfNull(onT23);
        ArgumentNullException.ThrowIfNull(onT24);
        ArgumentNullException.ThrowIfNull(onT25);
        ArgumentNullException.ThrowIfNull(onT26);
        ArgumentNullException.ThrowIfNull(onT27);
        ArgumentNullException.ThrowIfNull(onT28);
        ArgumentNullException.ThrowIfNull(onT29);
        ArgumentNullException.ThrowIfNull(onT30);
        return caseIndex switch
        {
            1 => onT0(value0),
            2 => onT1(value1),
            3 => onT2(value2),
            4 => onT3(value3),
            5 => onT4(value4),
            6 => onT5(value5),
            7 => onT6(value6),
            8 => onT7(value7),
            9 => onT8(value8),
            10 => onT9(value9),
            11 => onT10(value10),
            12 => onT11(value11),
            13 => onT12(value12),
            14 => onT13(value13),
            15 => onT14(value14),
            16 => onT15(value15),
            17 => onT16(value16),
            18 => onT17(value17),
            19 => onT18(value18),
            20 => onT19(value19),
            21 => onT20(value20),
            22 => onT21(value21),
            23 => onT22(value22),
            24 => onT23(value23),
            25 => onT24(value24),
            26 => onT25(value25),
            27 => onT26(value26),
            28 => onT27(value27),
            29 => onT28(value28),
            30 => onT29(value29),
            31 => onT30(value30),
            _ => throw InvalidCaseForOperation(),
        };
    }

    public void Switch(
        Action<T0> onT0,
        Action<T1> onT1,
        Action<T2> onT2,
        Action<T3> onT3,
        Action<T4> onT4,
        Action<T5> onT5,
        Action<T6> onT6,
        Action<T7> onT7,
        Action<T8> onT8,
        Action<T9> onT9,
        Action<T10> onT10,
        Action<T11> onT11,
        Action<T12> onT12,
        Action<T13> onT13,
        Action<T14> onT14,
        Action<T15> onT15,
        Action<T16> onT16,
        Action<T17> onT17,
        Action<T18> onT18,
        Action<T19> onT19,
        Action<T20> onT20,
        Action<T21> onT21,
        Action<T22> onT22,
        Action<T23> onT23,
        Action<T24> onT24,
        Action<T25> onT25,
        Action<T26> onT26,
        Action<T27> onT27,
        Action<T28> onT28,
        Action<T29> onT29,
        Action<T30> onT30)
    {
        ArgumentNullException.ThrowIfNull(onT0);
        ArgumentNullException.ThrowIfNull(onT1);
        ArgumentNullException.ThrowIfNull(onT2);
        ArgumentNullException.ThrowIfNull(onT3);
        ArgumentNullException.ThrowIfNull(onT4);
        ArgumentNullException.ThrowIfNull(onT5);
        ArgumentNullException.ThrowIfNull(onT6);
        ArgumentNullException.ThrowIfNull(onT7);
        ArgumentNullException.ThrowIfNull(onT8);
        ArgumentNullException.ThrowIfNull(onT9);
        ArgumentNullException.ThrowIfNull(onT10);
        ArgumentNullException.ThrowIfNull(onT11);
        ArgumentNullException.ThrowIfNull(onT12);
        ArgumentNullException.ThrowIfNull(onT13);
        ArgumentNullException.ThrowIfNull(onT14);
        ArgumentNullException.ThrowIfNull(onT15);
        ArgumentNullException.ThrowIfNull(onT16);
        ArgumentNullException.ThrowIfNull(onT17);
        ArgumentNullException.ThrowIfNull(onT18);
        ArgumentNullException.ThrowIfNull(onT19);
        ArgumentNullException.ThrowIfNull(onT20);
        ArgumentNullException.ThrowIfNull(onT21);
        ArgumentNullException.ThrowIfNull(onT22);
        ArgumentNullException.ThrowIfNull(onT23);
        ArgumentNullException.ThrowIfNull(onT24);
        ArgumentNullException.ThrowIfNull(onT25);
        ArgumentNullException.ThrowIfNull(onT26);
        ArgumentNullException.ThrowIfNull(onT27);
        ArgumentNullException.ThrowIfNull(onT28);
        ArgumentNullException.ThrowIfNull(onT29);
        ArgumentNullException.ThrowIfNull(onT30);
        switch (caseIndex)
        {
            case 1:
                onT0(value0);
                return;
            case 2:
                onT1(value1);
                return;
            case 3:
                onT2(value2);
                return;
            case 4:
                onT3(value3);
                return;
            case 5:
                onT4(value4);
                return;
            case 6:
                onT5(value5);
                return;
            case 7:
                onT6(value6);
                return;
            case 8:
                onT7(value7);
                return;
            case 9:
                onT8(value8);
                return;
            case 10:
                onT9(value9);
                return;
            case 11:
                onT10(value10);
                return;
            case 12:
                onT11(value11);
                return;
            case 13:
                onT12(value12);
                return;
            case 14:
                onT13(value13);
                return;
            case 15:
                onT14(value14);
                return;
            case 16:
                onT15(value15);
                return;
            case 17:
                onT16(value16);
                return;
            case 18:
                onT17(value17);
                return;
            case 19:
                onT18(value18);
                return;
            case 20:
                onT19(value19);
                return;
            case 21:
                onT20(value20);
                return;
            case 22:
                onT21(value21);
                return;
            case 23:
                onT22(value22);
                return;
            case 24:
                onT23(value23);
                return;
            case 25:
                onT24(value24);
                return;
            case 26:
                onT25(value25);
                return;
            case 27:
                onT26(value26);
                return;
            case 28:
                onT27(value27);
                return;
            case 29:
                onT28(value28);
                return;
            case 30:
                onT29(value29);
                return;
            case 31:
                onT30(value30);
                return;
            default:
                throw InvalidCaseForOperation();
        }
    }

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30>(T0 value) =>
        FromT0(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30>(T1 value) =>
        FromT1(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30>(T2 value) =>
        FromT2(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30>(T3 value) =>
        FromT3(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30>(T4 value) =>
        FromT4(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30>(T5 value) =>
        FromT5(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30>(T6 value) =>
        FromT6(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30>(T7 value) =>
        FromT7(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30>(T8 value) =>
        FromT8(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30>(T9 value) =>
        FromT9(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30>(T10 value) =>
        FromT10(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30>(T11 value) =>
        FromT11(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30>(T12 value) =>
        FromT12(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30>(T13 value) =>
        FromT13(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30>(T14 value) =>
        FromT14(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30>(T15 value) =>
        FromT15(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30>(T16 value) =>
        FromT16(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30>(T17 value) =>
        FromT17(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30>(T18 value) =>
        FromT18(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30>(T19 value) =>
        FromT19(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30>(T20 value) =>
        FromT20(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30>(T21 value) =>
        FromT21(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30>(T22 value) =>
        FromT22(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30>(T23 value) =>
        FromT23(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30>(T24 value) =>
        FromT24(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30>(T25 value) =>
        FromT25(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30>(T26 value) =>
        FromT26(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30>(T27 value) =>
        FromT27(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30>(T28 value) =>
        FromT28(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30>(T29 value) =>
        FromT29(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30>(T30 value) =>
        FromT30(value);

    public bool Equals(BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30> other) =>
        caseIndex == other.caseIndex
        && caseIndex switch
        {
            0 => true,
            1 => EqualityComparer<T0>.Default.Equals(value0, other.value0),
            2 => EqualityComparer<T1>.Default.Equals(value1, other.value1),
            3 => EqualityComparer<T2>.Default.Equals(value2, other.value2),
            4 => EqualityComparer<T3>.Default.Equals(value3, other.value3),
            5 => EqualityComparer<T4>.Default.Equals(value4, other.value4),
            6 => EqualityComparer<T5>.Default.Equals(value5, other.value5),
            7 => EqualityComparer<T6>.Default.Equals(value6, other.value6),
            8 => EqualityComparer<T7>.Default.Equals(value7, other.value7),
            9 => EqualityComparer<T8>.Default.Equals(value8, other.value8),
            10 => EqualityComparer<T9>.Default.Equals(value9, other.value9),
            11 => EqualityComparer<T10>.Default.Equals(value10, other.value10),
            12 => EqualityComparer<T11>.Default.Equals(value11, other.value11),
            13 => EqualityComparer<T12>.Default.Equals(value12, other.value12),
            14 => EqualityComparer<T13>.Default.Equals(value13, other.value13),
            15 => EqualityComparer<T14>.Default.Equals(value14, other.value14),
            16 => EqualityComparer<T15>.Default.Equals(value15, other.value15),
            17 => EqualityComparer<T16>.Default.Equals(value16, other.value16),
            18 => EqualityComparer<T17>.Default.Equals(value17, other.value17),
            19 => EqualityComparer<T18>.Default.Equals(value18, other.value18),
            20 => EqualityComparer<T19>.Default.Equals(value19, other.value19),
            21 => EqualityComparer<T20>.Default.Equals(value20, other.value20),
            22 => EqualityComparer<T21>.Default.Equals(value21, other.value21),
            23 => EqualityComparer<T22>.Default.Equals(value22, other.value22),
            24 => EqualityComparer<T23>.Default.Equals(value23, other.value23),
            25 => EqualityComparer<T24>.Default.Equals(value24, other.value24),
            26 => EqualityComparer<T25>.Default.Equals(value25, other.value25),
            27 => EqualityComparer<T26>.Default.Equals(value26, other.value26),
            28 => EqualityComparer<T27>.Default.Equals(value27, other.value27),
            29 => EqualityComparer<T28>.Default.Equals(value28, other.value28),
            30 => EqualityComparer<T29>.Default.Equals(value29, other.value29),
            31 => EqualityComparer<T30>.Default.Equals(value30, other.value30),
            _ => false,
        };

    public override bool Equals(object? obj) =>
        obj is BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30> other && Equals(other);

    public override int GetHashCode() =>
        caseIndex switch
        {
            0 => 0,
            1 => HashCode.Combine(1, EqualityComparer<T0>.Default.GetHashCode(value0!)),
            2 => HashCode.Combine(2, EqualityComparer<T1>.Default.GetHashCode(value1!)),
            3 => HashCode.Combine(3, EqualityComparer<T2>.Default.GetHashCode(value2!)),
            4 => HashCode.Combine(4, EqualityComparer<T3>.Default.GetHashCode(value3!)),
            5 => HashCode.Combine(5, EqualityComparer<T4>.Default.GetHashCode(value4!)),
            6 => HashCode.Combine(6, EqualityComparer<T5>.Default.GetHashCode(value5!)),
            7 => HashCode.Combine(7, EqualityComparer<T6>.Default.GetHashCode(value6!)),
            8 => HashCode.Combine(8, EqualityComparer<T7>.Default.GetHashCode(value7!)),
            9 => HashCode.Combine(9, EqualityComparer<T8>.Default.GetHashCode(value8!)),
            10 => HashCode.Combine(10, EqualityComparer<T9>.Default.GetHashCode(value9!)),
            11 => HashCode.Combine(11, EqualityComparer<T10>.Default.GetHashCode(value10!)),
            12 => HashCode.Combine(12, EqualityComparer<T11>.Default.GetHashCode(value11!)),
            13 => HashCode.Combine(13, EqualityComparer<T12>.Default.GetHashCode(value12!)),
            14 => HashCode.Combine(14, EqualityComparer<T13>.Default.GetHashCode(value13!)),
            15 => HashCode.Combine(15, EqualityComparer<T14>.Default.GetHashCode(value14!)),
            16 => HashCode.Combine(16, EqualityComparer<T15>.Default.GetHashCode(value15!)),
            17 => HashCode.Combine(17, EqualityComparer<T16>.Default.GetHashCode(value16!)),
            18 => HashCode.Combine(18, EqualityComparer<T17>.Default.GetHashCode(value17!)),
            19 => HashCode.Combine(19, EqualityComparer<T18>.Default.GetHashCode(value18!)),
            20 => HashCode.Combine(20, EqualityComparer<T19>.Default.GetHashCode(value19!)),
            21 => HashCode.Combine(21, EqualityComparer<T20>.Default.GetHashCode(value20!)),
            22 => HashCode.Combine(22, EqualityComparer<T21>.Default.GetHashCode(value21!)),
            23 => HashCode.Combine(23, EqualityComparer<T22>.Default.GetHashCode(value22!)),
            24 => HashCode.Combine(24, EqualityComparer<T23>.Default.GetHashCode(value23!)),
            25 => HashCode.Combine(25, EqualityComparer<T24>.Default.GetHashCode(value24!)),
            26 => HashCode.Combine(26, EqualityComparer<T25>.Default.GetHashCode(value25!)),
            27 => HashCode.Combine(27, EqualityComparer<T26>.Default.GetHashCode(value26!)),
            28 => HashCode.Combine(28, EqualityComparer<T27>.Default.GetHashCode(value27!)),
            29 => HashCode.Combine(29, EqualityComparer<T28>.Default.GetHashCode(value28!)),
            30 => HashCode.Combine(30, EqualityComparer<T29>.Default.GetHashCode(value29!)),
            31 => HashCode.Combine(31, EqualityComparer<T30>.Default.GetHashCode(value30!)),
            _ => 0,
        };

    public static bool operator ==(BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30> left, BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30> right) =>
        left.Equals(right);

    public static bool operator !=(BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30> left, BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30> right) =>
        !left.Equals(right);

    internal int ActiveCaseForCodec => caseIndex switch
    {
        1 => 0,
        2 => 1,
        3 => 2,
        4 => 3,
        5 => 4,
        6 => 5,
        7 => 6,
        8 => 7,
        9 => 8,
        10 => 9,
        11 => 10,
        12 => 11,
        13 => 12,
        14 => 13,
        15 => 14,
        16 => 15,
        17 => 16,
        18 => 17,
        19 => 18,
        20 => 19,
        21 => 20,
        22 => 21,
        23 => 22,
        24 => 23,
        25 => 24,
        26 => 25,
        27 => 26,
        28 => 27,
        29 => 28,
        30 => 29,
        31 => 30,
        _ => throw InvalidCaseForOperation(),
    };

    internal object? ValueForCodec => caseIndex switch
    {
        1 => value0,
        2 => value1,
        3 => value2,
        4 => value3,
        5 => value4,
        6 => value5,
        7 => value6,
        8 => value7,
        9 => value8,
        10 => value9,
        11 => value10,
        12 => value11,
        13 => value12,
        14 => value13,
        15 => value14,
        16 => value15,
        17 => value16,
        18 => value17,
        19 => value18,
        20 => value19,
        21 => value20,
        22 => value21,
        23 => value22,
        24 => value23,
        25 => value24,
        26 => value25,
        27 => value26,
        28 => value27,
        29 => value28,
        30 => value29,
        31 => value30,
        _ => throw InvalidCaseForOperation(),
    };

    private InvalidOperationException InvalidCase(int requested) =>
        new(
            caseIndex == 0
                ? "The BAML union is uninitialized."
                : $"The BAML union does not contain T{requested}.");

    private InvalidOperationException InvalidCaseForOperation() =>
        new("The BAML union is uninitialized.");
}

public readonly struct BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30, T31> : IEquatable<BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30, T31>>
{
    private readonly byte caseIndex;
    private readonly T0 value0;
    private readonly T1 value1;
    private readonly T2 value2;
    private readonly T3 value3;
    private readonly T4 value4;
    private readonly T5 value5;
    private readonly T6 value6;
    private readonly T7 value7;
    private readonly T8 value8;
    private readonly T9 value9;
    private readonly T10 value10;
    private readonly T11 value11;
    private readonly T12 value12;
    private readonly T13 value13;
    private readonly T14 value14;
    private readonly T15 value15;
    private readonly T16 value16;
    private readonly T17 value17;
    private readonly T18 value18;
    private readonly T19 value19;
    private readonly T20 value20;
    private readonly T21 value21;
    private readonly T22 value22;
    private readonly T23 value23;
    private readonly T24 value24;
    private readonly T25 value25;
    private readonly T26 value26;
    private readonly T27 value27;
    private readonly T28 value28;
    private readonly T29 value29;
    private readonly T30 value30;
    private readonly T31 value31;

    private BamlUnion(byte caseIndex, T0 value0, T1 value1, T2 value2, T3 value3, T4 value4, T5 value5, T6 value6, T7 value7, T8 value8, T9 value9, T10 value10, T11 value11, T12 value12, T13 value13, T14 value14, T15 value15, T16 value16, T17 value17, T18 value18, T19 value19, T20 value20, T21 value21, T22 value22, T23 value23, T24 value24, T25 value25, T26 value26, T27 value27, T28 value28, T29 value29, T30 value30, T31 value31)
    {
        this.caseIndex = caseIndex;
        this.value0 = value0;
        this.value1 = value1;
        this.value2 = value2;
        this.value3 = value3;
        this.value4 = value4;
        this.value5 = value5;
        this.value6 = value6;
        this.value7 = value7;
        this.value8 = value8;
        this.value9 = value9;
        this.value10 = value10;
        this.value11 = value11;
        this.value12 = value12;
        this.value13 = value13;
        this.value14 = value14;
        this.value15 = value15;
        this.value16 = value16;
        this.value17 = value17;
        this.value18 = value18;
        this.value19 = value19;
        this.value20 = value20;
        this.value21 = value21;
        this.value22 = value22;
        this.value23 = value23;
        this.value24 = value24;
        this.value25 = value25;
        this.value26 = value26;
        this.value27 = value27;
        this.value28 = value28;
        this.value29 = value29;
        this.value30 = value30;
        this.value31 = value31;
    }

    public bool IsT0 => caseIndex == 1;

    public T0 AsT0 => caseIndex == 1
        ? value0
        : throw InvalidCase(0);

    public bool IsT1 => caseIndex == 2;

    public T1 AsT1 => caseIndex == 2
        ? value1
        : throw InvalidCase(1);

    public bool IsT2 => caseIndex == 3;

    public T2 AsT2 => caseIndex == 3
        ? value2
        : throw InvalidCase(2);

    public bool IsT3 => caseIndex == 4;

    public T3 AsT3 => caseIndex == 4
        ? value3
        : throw InvalidCase(3);

    public bool IsT4 => caseIndex == 5;

    public T4 AsT4 => caseIndex == 5
        ? value4
        : throw InvalidCase(4);

    public bool IsT5 => caseIndex == 6;

    public T5 AsT5 => caseIndex == 6
        ? value5
        : throw InvalidCase(5);

    public bool IsT6 => caseIndex == 7;

    public T6 AsT6 => caseIndex == 7
        ? value6
        : throw InvalidCase(6);

    public bool IsT7 => caseIndex == 8;

    public T7 AsT7 => caseIndex == 8
        ? value7
        : throw InvalidCase(7);

    public bool IsT8 => caseIndex == 9;

    public T8 AsT8 => caseIndex == 9
        ? value8
        : throw InvalidCase(8);

    public bool IsT9 => caseIndex == 10;

    public T9 AsT9 => caseIndex == 10
        ? value9
        : throw InvalidCase(9);

    public bool IsT10 => caseIndex == 11;

    public T10 AsT10 => caseIndex == 11
        ? value10
        : throw InvalidCase(10);

    public bool IsT11 => caseIndex == 12;

    public T11 AsT11 => caseIndex == 12
        ? value11
        : throw InvalidCase(11);

    public bool IsT12 => caseIndex == 13;

    public T12 AsT12 => caseIndex == 13
        ? value12
        : throw InvalidCase(12);

    public bool IsT13 => caseIndex == 14;

    public T13 AsT13 => caseIndex == 14
        ? value13
        : throw InvalidCase(13);

    public bool IsT14 => caseIndex == 15;

    public T14 AsT14 => caseIndex == 15
        ? value14
        : throw InvalidCase(14);

    public bool IsT15 => caseIndex == 16;

    public T15 AsT15 => caseIndex == 16
        ? value15
        : throw InvalidCase(15);

    public bool IsT16 => caseIndex == 17;

    public T16 AsT16 => caseIndex == 17
        ? value16
        : throw InvalidCase(16);

    public bool IsT17 => caseIndex == 18;

    public T17 AsT17 => caseIndex == 18
        ? value17
        : throw InvalidCase(17);

    public bool IsT18 => caseIndex == 19;

    public T18 AsT18 => caseIndex == 19
        ? value18
        : throw InvalidCase(18);

    public bool IsT19 => caseIndex == 20;

    public T19 AsT19 => caseIndex == 20
        ? value19
        : throw InvalidCase(19);

    public bool IsT20 => caseIndex == 21;

    public T20 AsT20 => caseIndex == 21
        ? value20
        : throw InvalidCase(20);

    public bool IsT21 => caseIndex == 22;

    public T21 AsT21 => caseIndex == 22
        ? value21
        : throw InvalidCase(21);

    public bool IsT22 => caseIndex == 23;

    public T22 AsT22 => caseIndex == 23
        ? value22
        : throw InvalidCase(22);

    public bool IsT23 => caseIndex == 24;

    public T23 AsT23 => caseIndex == 24
        ? value23
        : throw InvalidCase(23);

    public bool IsT24 => caseIndex == 25;

    public T24 AsT24 => caseIndex == 25
        ? value24
        : throw InvalidCase(24);

    public bool IsT25 => caseIndex == 26;

    public T25 AsT25 => caseIndex == 26
        ? value25
        : throw InvalidCase(25);

    public bool IsT26 => caseIndex == 27;

    public T26 AsT26 => caseIndex == 27
        ? value26
        : throw InvalidCase(26);

    public bool IsT27 => caseIndex == 28;

    public T27 AsT27 => caseIndex == 28
        ? value27
        : throw InvalidCase(27);

    public bool IsT28 => caseIndex == 29;

    public T28 AsT28 => caseIndex == 29
        ? value28
        : throw InvalidCase(28);

    public bool IsT29 => caseIndex == 30;

    public T29 AsT29 => caseIndex == 30
        ? value29
        : throw InvalidCase(29);

    public bool IsT30 => caseIndex == 31;

    public T30 AsT30 => caseIndex == 31
        ? value30
        : throw InvalidCase(30);

    public bool IsT31 => caseIndex == 32;

    public T31 AsT31 => caseIndex == 32
        ? value31
        : throw InvalidCase(31);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30, T31> FromT0(T0 value) =>
        new(1, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30, T31> FromT1(T1 value) =>
        new(2, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30, T31> FromT2(T2 value) =>
        new(3, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30, T31> FromT3(T3 value) =>
        new(4, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30, T31> FromT4(T4 value) =>
        new(5, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30, T31> FromT5(T5 value) =>
        new(6, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30, T31> FromT6(T6 value) =>
        new(7, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30, T31> FromT7(T7 value) =>
        new(8, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30, T31> FromT8(T8 value) =>
        new(9, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30, T31> FromT9(T9 value) =>
        new(10, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30, T31> FromT10(T10 value) =>
        new(11, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30, T31> FromT11(T11 value) =>
        new(12, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30, T31> FromT12(T12 value) =>
        new(13, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30, T31> FromT13(T13 value) =>
        new(14, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30, T31> FromT14(T14 value) =>
        new(15, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30, T31> FromT15(T15 value) =>
        new(16, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30, T31> FromT16(T16 value) =>
        new(17, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30, T31> FromT17(T17 value) =>
        new(18, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30, T31> FromT18(T18 value) =>
        new(19, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30, T31> FromT19(T19 value) =>
        new(20, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30, T31> FromT20(T20 value) =>
        new(21, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30, T31> FromT21(T21 value) =>
        new(22, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30, T31> FromT22(T22 value) =>
        new(23, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30, T31> FromT23(T23 value) =>
        new(24, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30, T31> FromT24(T24 value) =>
        new(25, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30, T31> FromT25(T25 value) =>
        new(26, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30, T31> FromT26(T26 value) =>
        new(27, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30, T31> FromT27(T27 value) =>
        new(28, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30, T31> FromT28(T28 value) =>
        new(29, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30, T31> FromT29(T29 value) =>
        new(30, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30, T31> FromT30(T30 value) =>
        new(31, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value, default!);

    public static BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30, T31> FromT31(T31 value) =>
        new(32, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, default!, value);

    public TResult Match<TResult>(
        Func<T0, TResult> onT0,
        Func<T1, TResult> onT1,
        Func<T2, TResult> onT2,
        Func<T3, TResult> onT3,
        Func<T4, TResult> onT4,
        Func<T5, TResult> onT5,
        Func<T6, TResult> onT6,
        Func<T7, TResult> onT7,
        Func<T8, TResult> onT8,
        Func<T9, TResult> onT9,
        Func<T10, TResult> onT10,
        Func<T11, TResult> onT11,
        Func<T12, TResult> onT12,
        Func<T13, TResult> onT13,
        Func<T14, TResult> onT14,
        Func<T15, TResult> onT15,
        Func<T16, TResult> onT16,
        Func<T17, TResult> onT17,
        Func<T18, TResult> onT18,
        Func<T19, TResult> onT19,
        Func<T20, TResult> onT20,
        Func<T21, TResult> onT21,
        Func<T22, TResult> onT22,
        Func<T23, TResult> onT23,
        Func<T24, TResult> onT24,
        Func<T25, TResult> onT25,
        Func<T26, TResult> onT26,
        Func<T27, TResult> onT27,
        Func<T28, TResult> onT28,
        Func<T29, TResult> onT29,
        Func<T30, TResult> onT30,
        Func<T31, TResult> onT31)
    {
        ArgumentNullException.ThrowIfNull(onT0);
        ArgumentNullException.ThrowIfNull(onT1);
        ArgumentNullException.ThrowIfNull(onT2);
        ArgumentNullException.ThrowIfNull(onT3);
        ArgumentNullException.ThrowIfNull(onT4);
        ArgumentNullException.ThrowIfNull(onT5);
        ArgumentNullException.ThrowIfNull(onT6);
        ArgumentNullException.ThrowIfNull(onT7);
        ArgumentNullException.ThrowIfNull(onT8);
        ArgumentNullException.ThrowIfNull(onT9);
        ArgumentNullException.ThrowIfNull(onT10);
        ArgumentNullException.ThrowIfNull(onT11);
        ArgumentNullException.ThrowIfNull(onT12);
        ArgumentNullException.ThrowIfNull(onT13);
        ArgumentNullException.ThrowIfNull(onT14);
        ArgumentNullException.ThrowIfNull(onT15);
        ArgumentNullException.ThrowIfNull(onT16);
        ArgumentNullException.ThrowIfNull(onT17);
        ArgumentNullException.ThrowIfNull(onT18);
        ArgumentNullException.ThrowIfNull(onT19);
        ArgumentNullException.ThrowIfNull(onT20);
        ArgumentNullException.ThrowIfNull(onT21);
        ArgumentNullException.ThrowIfNull(onT22);
        ArgumentNullException.ThrowIfNull(onT23);
        ArgumentNullException.ThrowIfNull(onT24);
        ArgumentNullException.ThrowIfNull(onT25);
        ArgumentNullException.ThrowIfNull(onT26);
        ArgumentNullException.ThrowIfNull(onT27);
        ArgumentNullException.ThrowIfNull(onT28);
        ArgumentNullException.ThrowIfNull(onT29);
        ArgumentNullException.ThrowIfNull(onT30);
        ArgumentNullException.ThrowIfNull(onT31);
        return caseIndex switch
        {
            1 => onT0(value0),
            2 => onT1(value1),
            3 => onT2(value2),
            4 => onT3(value3),
            5 => onT4(value4),
            6 => onT5(value5),
            7 => onT6(value6),
            8 => onT7(value7),
            9 => onT8(value8),
            10 => onT9(value9),
            11 => onT10(value10),
            12 => onT11(value11),
            13 => onT12(value12),
            14 => onT13(value13),
            15 => onT14(value14),
            16 => onT15(value15),
            17 => onT16(value16),
            18 => onT17(value17),
            19 => onT18(value18),
            20 => onT19(value19),
            21 => onT20(value20),
            22 => onT21(value21),
            23 => onT22(value22),
            24 => onT23(value23),
            25 => onT24(value24),
            26 => onT25(value25),
            27 => onT26(value26),
            28 => onT27(value27),
            29 => onT28(value28),
            30 => onT29(value29),
            31 => onT30(value30),
            32 => onT31(value31),
            _ => throw InvalidCaseForOperation(),
        };
    }

    public void Switch(
        Action<T0> onT0,
        Action<T1> onT1,
        Action<T2> onT2,
        Action<T3> onT3,
        Action<T4> onT4,
        Action<T5> onT5,
        Action<T6> onT6,
        Action<T7> onT7,
        Action<T8> onT8,
        Action<T9> onT9,
        Action<T10> onT10,
        Action<T11> onT11,
        Action<T12> onT12,
        Action<T13> onT13,
        Action<T14> onT14,
        Action<T15> onT15,
        Action<T16> onT16,
        Action<T17> onT17,
        Action<T18> onT18,
        Action<T19> onT19,
        Action<T20> onT20,
        Action<T21> onT21,
        Action<T22> onT22,
        Action<T23> onT23,
        Action<T24> onT24,
        Action<T25> onT25,
        Action<T26> onT26,
        Action<T27> onT27,
        Action<T28> onT28,
        Action<T29> onT29,
        Action<T30> onT30,
        Action<T31> onT31)
    {
        ArgumentNullException.ThrowIfNull(onT0);
        ArgumentNullException.ThrowIfNull(onT1);
        ArgumentNullException.ThrowIfNull(onT2);
        ArgumentNullException.ThrowIfNull(onT3);
        ArgumentNullException.ThrowIfNull(onT4);
        ArgumentNullException.ThrowIfNull(onT5);
        ArgumentNullException.ThrowIfNull(onT6);
        ArgumentNullException.ThrowIfNull(onT7);
        ArgumentNullException.ThrowIfNull(onT8);
        ArgumentNullException.ThrowIfNull(onT9);
        ArgumentNullException.ThrowIfNull(onT10);
        ArgumentNullException.ThrowIfNull(onT11);
        ArgumentNullException.ThrowIfNull(onT12);
        ArgumentNullException.ThrowIfNull(onT13);
        ArgumentNullException.ThrowIfNull(onT14);
        ArgumentNullException.ThrowIfNull(onT15);
        ArgumentNullException.ThrowIfNull(onT16);
        ArgumentNullException.ThrowIfNull(onT17);
        ArgumentNullException.ThrowIfNull(onT18);
        ArgumentNullException.ThrowIfNull(onT19);
        ArgumentNullException.ThrowIfNull(onT20);
        ArgumentNullException.ThrowIfNull(onT21);
        ArgumentNullException.ThrowIfNull(onT22);
        ArgumentNullException.ThrowIfNull(onT23);
        ArgumentNullException.ThrowIfNull(onT24);
        ArgumentNullException.ThrowIfNull(onT25);
        ArgumentNullException.ThrowIfNull(onT26);
        ArgumentNullException.ThrowIfNull(onT27);
        ArgumentNullException.ThrowIfNull(onT28);
        ArgumentNullException.ThrowIfNull(onT29);
        ArgumentNullException.ThrowIfNull(onT30);
        ArgumentNullException.ThrowIfNull(onT31);
        switch (caseIndex)
        {
            case 1:
                onT0(value0);
                return;
            case 2:
                onT1(value1);
                return;
            case 3:
                onT2(value2);
                return;
            case 4:
                onT3(value3);
                return;
            case 5:
                onT4(value4);
                return;
            case 6:
                onT5(value5);
                return;
            case 7:
                onT6(value6);
                return;
            case 8:
                onT7(value7);
                return;
            case 9:
                onT8(value8);
                return;
            case 10:
                onT9(value9);
                return;
            case 11:
                onT10(value10);
                return;
            case 12:
                onT11(value11);
                return;
            case 13:
                onT12(value12);
                return;
            case 14:
                onT13(value13);
                return;
            case 15:
                onT14(value14);
                return;
            case 16:
                onT15(value15);
                return;
            case 17:
                onT16(value16);
                return;
            case 18:
                onT17(value17);
                return;
            case 19:
                onT18(value18);
                return;
            case 20:
                onT19(value19);
                return;
            case 21:
                onT20(value20);
                return;
            case 22:
                onT21(value21);
                return;
            case 23:
                onT22(value22);
                return;
            case 24:
                onT23(value23);
                return;
            case 25:
                onT24(value24);
                return;
            case 26:
                onT25(value25);
                return;
            case 27:
                onT26(value26);
                return;
            case 28:
                onT27(value27);
                return;
            case 29:
                onT28(value28);
                return;
            case 30:
                onT29(value29);
                return;
            case 31:
                onT30(value30);
                return;
            case 32:
                onT31(value31);
                return;
            default:
                throw InvalidCaseForOperation();
        }
    }

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30, T31>(T0 value) =>
        FromT0(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30, T31>(T1 value) =>
        FromT1(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30, T31>(T2 value) =>
        FromT2(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30, T31>(T3 value) =>
        FromT3(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30, T31>(T4 value) =>
        FromT4(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30, T31>(T5 value) =>
        FromT5(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30, T31>(T6 value) =>
        FromT6(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30, T31>(T7 value) =>
        FromT7(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30, T31>(T8 value) =>
        FromT8(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30, T31>(T9 value) =>
        FromT9(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30, T31>(T10 value) =>
        FromT10(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30, T31>(T11 value) =>
        FromT11(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30, T31>(T12 value) =>
        FromT12(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30, T31>(T13 value) =>
        FromT13(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30, T31>(T14 value) =>
        FromT14(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30, T31>(T15 value) =>
        FromT15(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30, T31>(T16 value) =>
        FromT16(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30, T31>(T17 value) =>
        FromT17(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30, T31>(T18 value) =>
        FromT18(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30, T31>(T19 value) =>
        FromT19(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30, T31>(T20 value) =>
        FromT20(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30, T31>(T21 value) =>
        FromT21(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30, T31>(T22 value) =>
        FromT22(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30, T31>(T23 value) =>
        FromT23(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30, T31>(T24 value) =>
        FromT24(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30, T31>(T25 value) =>
        FromT25(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30, T31>(T26 value) =>
        FromT26(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30, T31>(T27 value) =>
        FromT27(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30, T31>(T28 value) =>
        FromT28(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30, T31>(T29 value) =>
        FromT29(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30, T31>(T30 value) =>
        FromT30(value);

    public static implicit operator BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30, T31>(T31 value) =>
        FromT31(value);

    public bool Equals(BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30, T31> other) =>
        caseIndex == other.caseIndex
        && caseIndex switch
        {
            0 => true,
            1 => EqualityComparer<T0>.Default.Equals(value0, other.value0),
            2 => EqualityComparer<T1>.Default.Equals(value1, other.value1),
            3 => EqualityComparer<T2>.Default.Equals(value2, other.value2),
            4 => EqualityComparer<T3>.Default.Equals(value3, other.value3),
            5 => EqualityComparer<T4>.Default.Equals(value4, other.value4),
            6 => EqualityComparer<T5>.Default.Equals(value5, other.value5),
            7 => EqualityComparer<T6>.Default.Equals(value6, other.value6),
            8 => EqualityComparer<T7>.Default.Equals(value7, other.value7),
            9 => EqualityComparer<T8>.Default.Equals(value8, other.value8),
            10 => EqualityComparer<T9>.Default.Equals(value9, other.value9),
            11 => EqualityComparer<T10>.Default.Equals(value10, other.value10),
            12 => EqualityComparer<T11>.Default.Equals(value11, other.value11),
            13 => EqualityComparer<T12>.Default.Equals(value12, other.value12),
            14 => EqualityComparer<T13>.Default.Equals(value13, other.value13),
            15 => EqualityComparer<T14>.Default.Equals(value14, other.value14),
            16 => EqualityComparer<T15>.Default.Equals(value15, other.value15),
            17 => EqualityComparer<T16>.Default.Equals(value16, other.value16),
            18 => EqualityComparer<T17>.Default.Equals(value17, other.value17),
            19 => EqualityComparer<T18>.Default.Equals(value18, other.value18),
            20 => EqualityComparer<T19>.Default.Equals(value19, other.value19),
            21 => EqualityComparer<T20>.Default.Equals(value20, other.value20),
            22 => EqualityComparer<T21>.Default.Equals(value21, other.value21),
            23 => EqualityComparer<T22>.Default.Equals(value22, other.value22),
            24 => EqualityComparer<T23>.Default.Equals(value23, other.value23),
            25 => EqualityComparer<T24>.Default.Equals(value24, other.value24),
            26 => EqualityComparer<T25>.Default.Equals(value25, other.value25),
            27 => EqualityComparer<T26>.Default.Equals(value26, other.value26),
            28 => EqualityComparer<T27>.Default.Equals(value27, other.value27),
            29 => EqualityComparer<T28>.Default.Equals(value28, other.value28),
            30 => EqualityComparer<T29>.Default.Equals(value29, other.value29),
            31 => EqualityComparer<T30>.Default.Equals(value30, other.value30),
            32 => EqualityComparer<T31>.Default.Equals(value31, other.value31),
            _ => false,
        };

    public override bool Equals(object? obj) =>
        obj is BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30, T31> other && Equals(other);

    public override int GetHashCode() =>
        caseIndex switch
        {
            0 => 0,
            1 => HashCode.Combine(1, EqualityComparer<T0>.Default.GetHashCode(value0!)),
            2 => HashCode.Combine(2, EqualityComparer<T1>.Default.GetHashCode(value1!)),
            3 => HashCode.Combine(3, EqualityComparer<T2>.Default.GetHashCode(value2!)),
            4 => HashCode.Combine(4, EqualityComparer<T3>.Default.GetHashCode(value3!)),
            5 => HashCode.Combine(5, EqualityComparer<T4>.Default.GetHashCode(value4!)),
            6 => HashCode.Combine(6, EqualityComparer<T5>.Default.GetHashCode(value5!)),
            7 => HashCode.Combine(7, EqualityComparer<T6>.Default.GetHashCode(value6!)),
            8 => HashCode.Combine(8, EqualityComparer<T7>.Default.GetHashCode(value7!)),
            9 => HashCode.Combine(9, EqualityComparer<T8>.Default.GetHashCode(value8!)),
            10 => HashCode.Combine(10, EqualityComparer<T9>.Default.GetHashCode(value9!)),
            11 => HashCode.Combine(11, EqualityComparer<T10>.Default.GetHashCode(value10!)),
            12 => HashCode.Combine(12, EqualityComparer<T11>.Default.GetHashCode(value11!)),
            13 => HashCode.Combine(13, EqualityComparer<T12>.Default.GetHashCode(value12!)),
            14 => HashCode.Combine(14, EqualityComparer<T13>.Default.GetHashCode(value13!)),
            15 => HashCode.Combine(15, EqualityComparer<T14>.Default.GetHashCode(value14!)),
            16 => HashCode.Combine(16, EqualityComparer<T15>.Default.GetHashCode(value15!)),
            17 => HashCode.Combine(17, EqualityComparer<T16>.Default.GetHashCode(value16!)),
            18 => HashCode.Combine(18, EqualityComparer<T17>.Default.GetHashCode(value17!)),
            19 => HashCode.Combine(19, EqualityComparer<T18>.Default.GetHashCode(value18!)),
            20 => HashCode.Combine(20, EqualityComparer<T19>.Default.GetHashCode(value19!)),
            21 => HashCode.Combine(21, EqualityComparer<T20>.Default.GetHashCode(value20!)),
            22 => HashCode.Combine(22, EqualityComparer<T21>.Default.GetHashCode(value21!)),
            23 => HashCode.Combine(23, EqualityComparer<T22>.Default.GetHashCode(value22!)),
            24 => HashCode.Combine(24, EqualityComparer<T23>.Default.GetHashCode(value23!)),
            25 => HashCode.Combine(25, EqualityComparer<T24>.Default.GetHashCode(value24!)),
            26 => HashCode.Combine(26, EqualityComparer<T25>.Default.GetHashCode(value25!)),
            27 => HashCode.Combine(27, EqualityComparer<T26>.Default.GetHashCode(value26!)),
            28 => HashCode.Combine(28, EqualityComparer<T27>.Default.GetHashCode(value27!)),
            29 => HashCode.Combine(29, EqualityComparer<T28>.Default.GetHashCode(value28!)),
            30 => HashCode.Combine(30, EqualityComparer<T29>.Default.GetHashCode(value29!)),
            31 => HashCode.Combine(31, EqualityComparer<T30>.Default.GetHashCode(value30!)),
            32 => HashCode.Combine(32, EqualityComparer<T31>.Default.GetHashCode(value31!)),
            _ => 0,
        };

    public static bool operator ==(BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30, T31> left, BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30, T31> right) =>
        left.Equals(right);

    public static bool operator !=(BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30, T31> left, BamlUnion<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17, T18, T19, T20, T21, T22, T23, T24, T25, T26, T27, T28, T29, T30, T31> right) =>
        !left.Equals(right);

    internal int ActiveCaseForCodec => caseIndex switch
    {
        1 => 0,
        2 => 1,
        3 => 2,
        4 => 3,
        5 => 4,
        6 => 5,
        7 => 6,
        8 => 7,
        9 => 8,
        10 => 9,
        11 => 10,
        12 => 11,
        13 => 12,
        14 => 13,
        15 => 14,
        16 => 15,
        17 => 16,
        18 => 17,
        19 => 18,
        20 => 19,
        21 => 20,
        22 => 21,
        23 => 22,
        24 => 23,
        25 => 24,
        26 => 25,
        27 => 26,
        28 => 27,
        29 => 28,
        30 => 29,
        31 => 30,
        32 => 31,
        _ => throw InvalidCaseForOperation(),
    };

    internal object? ValueForCodec => caseIndex switch
    {
        1 => value0,
        2 => value1,
        3 => value2,
        4 => value3,
        5 => value4,
        6 => value5,
        7 => value6,
        8 => value7,
        9 => value8,
        10 => value9,
        11 => value10,
        12 => value11,
        13 => value12,
        14 => value13,
        15 => value14,
        16 => value15,
        17 => value16,
        18 => value17,
        19 => value18,
        20 => value19,
        21 => value20,
        22 => value21,
        23 => value22,
        24 => value23,
        25 => value24,
        26 => value25,
        27 => value26,
        28 => value27,
        29 => value28,
        30 => value29,
        31 => value30,
        32 => value31,
        _ => throw InvalidCaseForOperation(),
    };

    private InvalidOperationException InvalidCase(int requested) =>
        new(
            caseIndex == 0
                ? "The BAML union is uninitialized."
                : $"The BAML union does not contain T{requested}.");

    private InvalidOperationException InvalidCaseForOperation() =>
        new("The BAML union is uninitialized.");
}
