#nullable enable

namespace Baml;

public static class BamlCallback
{
    public static Func<Task<TResult>> FromSync<TResult>(
        Func<TResult> callback)
    {
        ArgumentNullException.ThrowIfNull(callback);

        return () => Task.FromResult(callback());
    }

    public static Func<T1, Task<TResult>> FromSync<T1, TResult>(
        Func<T1, TResult> callback)
    {
        ArgumentNullException.ThrowIfNull(callback);

        return (value1) => Task.FromResult(callback(value1));
    }

    public static Func<T1, T2, Task<TResult>> FromSync<T1, T2, TResult>(
        Func<T1, T2, TResult> callback)
    {
        ArgumentNullException.ThrowIfNull(callback);

        return (value1, value2) => Task.FromResult(callback(value1, value2));
    }

    public static Func<T1, T2, T3, Task<TResult>> FromSync<T1, T2, T3, TResult>(
        Func<T1, T2, T3, TResult> callback)
    {
        ArgumentNullException.ThrowIfNull(callback);

        return (value1, value2, value3) => Task.FromResult(callback(value1, value2, value3));
    }

    public static Func<T1, T2, T3, T4, Task<TResult>> FromSync<T1, T2, T3, T4, TResult>(
        Func<T1, T2, T3, T4, TResult> callback)
    {
        ArgumentNullException.ThrowIfNull(callback);

        return (value1, value2, value3, value4) => Task.FromResult(callback(value1, value2, value3, value4));
    }

    public static Func<T1, T2, T3, T4, T5, Task<TResult>> FromSync<T1, T2, T3, T4, T5, TResult>(
        Func<T1, T2, T3, T4, T5, TResult> callback)
    {
        ArgumentNullException.ThrowIfNull(callback);

        return (value1, value2, value3, value4, value5) => Task.FromResult(callback(value1, value2, value3, value4, value5));
    }

    public static Func<T1, T2, T3, T4, T5, T6, Task<TResult>> FromSync<T1, T2, T3, T4, T5, T6, TResult>(
        Func<T1, T2, T3, T4, T5, T6, TResult> callback)
    {
        ArgumentNullException.ThrowIfNull(callback);

        return (value1, value2, value3, value4, value5, value6) => Task.FromResult(callback(value1, value2, value3, value4, value5, value6));
    }

    public static Func<T1, T2, T3, T4, T5, T6, T7, Task<TResult>> FromSync<T1, T2, T3, T4, T5, T6, T7, TResult>(
        Func<T1, T2, T3, T4, T5, T6, T7, TResult> callback)
    {
        ArgumentNullException.ThrowIfNull(callback);

        return (value1, value2, value3, value4, value5, value6, value7) => Task.FromResult(callback(value1, value2, value3, value4, value5, value6, value7));
    }

    public static Func<T1, T2, T3, T4, T5, T6, T7, T8, Task<TResult>> FromSync<T1, T2, T3, T4, T5, T6, T7, T8, TResult>(
        Func<T1, T2, T3, T4, T5, T6, T7, T8, TResult> callback)
    {
        ArgumentNullException.ThrowIfNull(callback);

        return (value1, value2, value3, value4, value5, value6, value7, value8) => Task.FromResult(callback(value1, value2, value3, value4, value5, value6, value7, value8));
    }

    public static Func<T1, T2, T3, T4, T5, T6, T7, T8, T9, Task<TResult>> FromSync<T1, T2, T3, T4, T5, T6, T7, T8, T9, TResult>(
        Func<T1, T2, T3, T4, T5, T6, T7, T8, T9, TResult> callback)
    {
        ArgumentNullException.ThrowIfNull(callback);

        return (value1, value2, value3, value4, value5, value6, value7, value8, value9) => Task.FromResult(callback(value1, value2, value3, value4, value5, value6, value7, value8, value9));
    }

    public static Func<T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, Task<TResult>> FromSync<T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, TResult>(
        Func<T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, TResult> callback)
    {
        ArgumentNullException.ThrowIfNull(callback);

        return (value1, value2, value3, value4, value5, value6, value7, value8, value9, value10) => Task.FromResult(callback(value1, value2, value3, value4, value5, value6, value7, value8, value9, value10));
    }

    public static Func<T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, Task<TResult>> FromSync<T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, TResult>(
        Func<T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, TResult> callback)
    {
        ArgumentNullException.ThrowIfNull(callback);

        return (value1, value2, value3, value4, value5, value6, value7, value8, value9, value10, value11) => Task.FromResult(callback(value1, value2, value3, value4, value5, value6, value7, value8, value9, value10, value11));
    }

    public static Func<T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, Task<TResult>> FromSync<T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, TResult>(
        Func<T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, TResult> callback)
    {
        ArgumentNullException.ThrowIfNull(callback);

        return (value1, value2, value3, value4, value5, value6, value7, value8, value9, value10, value11, value12) => Task.FromResult(callback(value1, value2, value3, value4, value5, value6, value7, value8, value9, value10, value11, value12));
    }

    public static Func<T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, Task<TResult>> FromSync<T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, TResult>(
        Func<T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, TResult> callback)
    {
        ArgumentNullException.ThrowIfNull(callback);

        return (value1, value2, value3, value4, value5, value6, value7, value8, value9, value10, value11, value12, value13) => Task.FromResult(callback(value1, value2, value3, value4, value5, value6, value7, value8, value9, value10, value11, value12, value13));
    }

    public static Func<T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, Task<TResult>> FromSync<T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, TResult>(
        Func<T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, TResult> callback)
    {
        ArgumentNullException.ThrowIfNull(callback);

        return (value1, value2, value3, value4, value5, value6, value7, value8, value9, value10, value11, value12, value13, value14) => Task.FromResult(callback(value1, value2, value3, value4, value5, value6, value7, value8, value9, value10, value11, value12, value13, value14));
    }

    public static Func<T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, Task<TResult>> FromSync<T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, TResult>(
        Func<T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, TResult> callback)
    {
        ArgumentNullException.ThrowIfNull(callback);

        return (value1, value2, value3, value4, value5, value6, value7, value8, value9, value10, value11, value12, value13, value14, value15) => Task.FromResult(callback(value1, value2, value3, value4, value5, value6, value7, value8, value9, value10, value11, value12, value13, value14, value15));
    }

    public static Func<T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, Task<TResult>> FromSync<T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, TResult>(
        Func<T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, TResult> callback)
    {
        ArgumentNullException.ThrowIfNull(callback);

        return (value1, value2, value3, value4, value5, value6, value7, value8, value9, value10, value11, value12, value13, value14, value15, value16) => Task.FromResult(callback(value1, value2, value3, value4, value5, value6, value7, value8, value9, value10, value11, value12, value13, value14, value15, value16));
    }

    public static Func<Task> FromSync(
        Action callback)
    {
        ArgumentNullException.ThrowIfNull(callback);

        return () =>
        {
            callback();
            return Task.CompletedTask;
        };
    }

    public static Func<T1, Task> FromSync<T1>(
        Action<T1> callback)
    {
        ArgumentNullException.ThrowIfNull(callback);

        return (value1) =>
        {
            callback(value1);
            return Task.CompletedTask;
        };
    }

    public static Func<T1, T2, Task> FromSync<T1, T2>(
        Action<T1, T2> callback)
    {
        ArgumentNullException.ThrowIfNull(callback);

        return (value1, value2) =>
        {
            callback(value1, value2);
            return Task.CompletedTask;
        };
    }

    public static Func<T1, T2, T3, Task> FromSync<T1, T2, T3>(
        Action<T1, T2, T3> callback)
    {
        ArgumentNullException.ThrowIfNull(callback);

        return (value1, value2, value3) =>
        {
            callback(value1, value2, value3);
            return Task.CompletedTask;
        };
    }

    public static Func<T1, T2, T3, T4, Task> FromSync<T1, T2, T3, T4>(
        Action<T1, T2, T3, T4> callback)
    {
        ArgumentNullException.ThrowIfNull(callback);

        return (value1, value2, value3, value4) =>
        {
            callback(value1, value2, value3, value4);
            return Task.CompletedTask;
        };
    }

    public static Func<T1, T2, T3, T4, T5, Task> FromSync<T1, T2, T3, T4, T5>(
        Action<T1, T2, T3, T4, T5> callback)
    {
        ArgumentNullException.ThrowIfNull(callback);

        return (value1, value2, value3, value4, value5) =>
        {
            callback(value1, value2, value3, value4, value5);
            return Task.CompletedTask;
        };
    }

    public static Func<T1, T2, T3, T4, T5, T6, Task> FromSync<T1, T2, T3, T4, T5, T6>(
        Action<T1, T2, T3, T4, T5, T6> callback)
    {
        ArgumentNullException.ThrowIfNull(callback);

        return (value1, value2, value3, value4, value5, value6) =>
        {
            callback(value1, value2, value3, value4, value5, value6);
            return Task.CompletedTask;
        };
    }

    public static Func<T1, T2, T3, T4, T5, T6, T7, Task> FromSync<T1, T2, T3, T4, T5, T6, T7>(
        Action<T1, T2, T3, T4, T5, T6, T7> callback)
    {
        ArgumentNullException.ThrowIfNull(callback);

        return (value1, value2, value3, value4, value5, value6, value7) =>
        {
            callback(value1, value2, value3, value4, value5, value6, value7);
            return Task.CompletedTask;
        };
    }

    public static Func<T1, T2, T3, T4, T5, T6, T7, T8, Task> FromSync<T1, T2, T3, T4, T5, T6, T7, T8>(
        Action<T1, T2, T3, T4, T5, T6, T7, T8> callback)
    {
        ArgumentNullException.ThrowIfNull(callback);

        return (value1, value2, value3, value4, value5, value6, value7, value8) =>
        {
            callback(value1, value2, value3, value4, value5, value6, value7, value8);
            return Task.CompletedTask;
        };
    }

    public static Func<T1, T2, T3, T4, T5, T6, T7, T8, T9, Task> FromSync<T1, T2, T3, T4, T5, T6, T7, T8, T9>(
        Action<T1, T2, T3, T4, T5, T6, T7, T8, T9> callback)
    {
        ArgumentNullException.ThrowIfNull(callback);

        return (value1, value2, value3, value4, value5, value6, value7, value8, value9) =>
        {
            callback(value1, value2, value3, value4, value5, value6, value7, value8, value9);
            return Task.CompletedTask;
        };
    }

    public static Func<T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, Task> FromSync<T1, T2, T3, T4, T5, T6, T7, T8, T9, T10>(
        Action<T1, T2, T3, T4, T5, T6, T7, T8, T9, T10> callback)
    {
        ArgumentNullException.ThrowIfNull(callback);

        return (value1, value2, value3, value4, value5, value6, value7, value8, value9, value10) =>
        {
            callback(value1, value2, value3, value4, value5, value6, value7, value8, value9, value10);
            return Task.CompletedTask;
        };
    }

    public static Func<T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, Task> FromSync<T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11>(
        Action<T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11> callback)
    {
        ArgumentNullException.ThrowIfNull(callback);

        return (value1, value2, value3, value4, value5, value6, value7, value8, value9, value10, value11) =>
        {
            callback(value1, value2, value3, value4, value5, value6, value7, value8, value9, value10, value11);
            return Task.CompletedTask;
        };
    }

    public static Func<T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, Task> FromSync<T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12>(
        Action<T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12> callback)
    {
        ArgumentNullException.ThrowIfNull(callback);

        return (value1, value2, value3, value4, value5, value6, value7, value8, value9, value10, value11, value12) =>
        {
            callback(value1, value2, value3, value4, value5, value6, value7, value8, value9, value10, value11, value12);
            return Task.CompletedTask;
        };
    }

    public static Func<T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, Task> FromSync<T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13>(
        Action<T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13> callback)
    {
        ArgumentNullException.ThrowIfNull(callback);

        return (value1, value2, value3, value4, value5, value6, value7, value8, value9, value10, value11, value12, value13) =>
        {
            callback(value1, value2, value3, value4, value5, value6, value7, value8, value9, value10, value11, value12, value13);
            return Task.CompletedTask;
        };
    }

    public static Func<T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, Task> FromSync<T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14>(
        Action<T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14> callback)
    {
        ArgumentNullException.ThrowIfNull(callback);

        return (value1, value2, value3, value4, value5, value6, value7, value8, value9, value10, value11, value12, value13, value14) =>
        {
            callback(value1, value2, value3, value4, value5, value6, value7, value8, value9, value10, value11, value12, value13, value14);
            return Task.CompletedTask;
        };
    }

    public static Func<T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, Task> FromSync<T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15>(
        Action<T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15> callback)
    {
        ArgumentNullException.ThrowIfNull(callback);

        return (value1, value2, value3, value4, value5, value6, value7, value8, value9, value10, value11, value12, value13, value14, value15) =>
        {
            callback(value1, value2, value3, value4, value5, value6, value7, value8, value9, value10, value11, value12, value13, value14, value15);
            return Task.CompletedTask;
        };
    }
    public static Func<T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, Task> FromSync<T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16>(
        Action<T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16> callback)
    {
        ArgumentNullException.ThrowIfNull(callback);

        return (value1, value2, value3, value4, value5, value6, value7, value8, value9, value10, value11, value12, value13, value14, value15, value16) =>
        {
            callback(value1, value2, value3, value4, value5, value6, value7, value8, value9, value10, value11, value12, value13, value14, value15, value16);
            return Task.CompletedTask;
        };
    }
}
