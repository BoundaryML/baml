using Baml.Cffi;
using BamlBridge.Cffi.V1;
using Google.Protobuf;

namespace Baml.Proto;

internal sealed class HostCallArguments : IDisposable
{
    private HostCallArguments(BamlToHostCall call, OutboundOwnershipScope ownership, NativeApi api)
    {
        Call = call;
        Ownership = ownership;
        Api = api;
    }

    internal BamlToHostCall Call { get; }

    internal OutboundOwnershipScope Ownership { get; }

    internal NativeApi Api { get; }

    internal static HostCallArguments Parse(ReadOnlySpan<byte> bytes, NativeApi api)
    {
        ArgumentNullException.ThrowIfNull(api);
        BamlToHostCall call;
        try
        {
            call = BamlToHostCall.Parser.ParseFrom(bytes);
        }
        catch (InvalidProtocolBufferException error)
        {
            throw new BamlProtocolException(
                "The native bridge supplied malformed host callback arguments.",
                error.Message);
        }

        return new HostCallArguments(call, OutboundOwnershipScope.Create(call, api), api);
    }

    public void Dispose() => Ownership.Dispose();
}
