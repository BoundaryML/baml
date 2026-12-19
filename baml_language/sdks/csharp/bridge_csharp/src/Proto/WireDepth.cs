using BamlBridge.Cffi.V1;

namespace Baml.Proto;

internal static class WireDepth
{
    internal const int Limit = 100;

    internal const int Argument = 2;

    internal const int Result = 1;

    internal static bool Fits(InboundValue value, int enclosing)
    {
        ArgumentNullException.ThrowIfNull(value);
        return ValueFits(value, enclosing);
    }

    internal static void Require(InboundValue value, int enclosing, string path)
    {
        if (!Fits(value, enclosing))
        {
            throw new BamlTypeMappingException(
                typeof(InboundValue),
                "wire value",
                path,
                $"The value at {path} nests deeper than the {Limit} protobuf messages the wire carries.",
                fault: BamlTypeMappingFault.ExceedsLimit);
        }
    }

    private static bool ValueFits(InboundValue value, int level)
    {
        if (level > Limit)
        {
            return false;
        }

        if (value.ValueType is { } statement && !TypeFits(statement, level + 1))
        {
            return false;
        }

        switch (value.ValueCase)
        {
            case InboundValue.ValueOneofCase.None:
            case InboundValue.ValueOneofCase.StringValue:
            case InboundValue.ValueOneofCase.IntValue:
            case InboundValue.ValueOneofCase.FloatValue:
            case InboundValue.ValueOneofCase.BoolValue:
            case InboundValue.ValueOneofCase.Uint8ArrayValue:
            case InboundValue.ValueOneofCase.BigintValue:
            case InboundValue.ValueOneofCase.JsNumberValue:
                return true;
            case InboundValue.ValueOneofCase.EnumValue:
            case InboundValue.ValueOneofCase.Handle:
                return level + 1 <= Limit;
            case InboundValue.ValueOneofCase.ListValue:
                return level + 1 <= Limit
                    && value.ListValue.Values.All(item => ValueFits(item, level + 2));
            case InboundValue.ValueOneofCase.MapValue:
                return level + 1 <= Limit
                    && value.MapValue.Entries.All(entry => EntryFits(entry, level + 2));
            case InboundValue.ValueOneofCase.ClassValue:
                return level + 1 <= Limit
                    && value.ClassValue.Fields.All(entry => EntryFits(entry, level + 2));
            case InboundValue.ValueOneofCase.TyValue:
                return TypeFits(value.TyValue, level + 1);
            case InboundValue.ValueOneofCase.MediaValue:
                return level + 1 + MediaDepth(value.MediaValue) <= Limit;
            case InboundValue.ValueOneofCase.PromptAstValue:
                return PromptFits(value.PromptAstValue, level + 1);
            default:
                throw new BamlProtocolException(
                    "The managed bridge cannot measure an inbound value it does not know.",
                    $"InboundValue case {value.ValueCase} has no wire depth.");
        }
    }

    private static bool EntryFits(InboundMapEntry entry, int level)
    {
        if (level > Limit)
        {
            return false;
        }

        if (entry.KeyCase == InboundMapEntry.KeyOneofCase.EnumKey && level + 1 > Limit)
        {
            return false;
        }

        return entry.Value is null || ValueFits(entry.Value, level + 1);
    }

    private static bool TypeFits(BamlTy type, int level)
    {
        if (level > Limit)
        {
            return false;
        }

        bool Nested(BamlTy? child) => child is null || TypeFits(child, level + 2);
        bool AllNested(IEnumerable<BamlTy> children) => children.All(child => TypeFits(child, level + 2));
        switch (type.TyCase)
        {
            case BamlTy.TyOneofCase.None:
                return true;
            case BamlTy.TyOneofCase.Primitive:
            case BamlTy.TyOneofCase.Enum:
            case BamlTy.TyOneofCase.Literal:
            case BamlTy.TyOneofCase.Unknown:
            case BamlTy.TyOneofCase.Media:
            case BamlTy.TyOneofCase.EnumVariant:
            case BamlTy.TyOneofCase.MetaType:
            case BamlTy.TyOneofCase.Resource:
            case BamlTy.TyOneofCase.PromptAst:
            case BamlTy.TyOneofCase.TypeVar:
            case BamlTy.TyOneofCase.Never:
                return level + 1 <= Limit;
            case BamlTy.TyOneofCase.ClassTy:
                return level + 1 <= Limit && AllNested(type.ClassTy.TypeArgs);
            case BamlTy.TyOneofCase.TypeAlias:
                return level + 1 <= Limit && AllNested(type.TypeAlias.TypeArgs);
            case BamlTy.TyOneofCase.List:
                return level + 1 <= Limit && Nested(type.List.Item);
            case BamlTy.TyOneofCase.Map:
                return level + 1 <= Limit && Nested(type.Map.Key) && Nested(type.Map.Value);
            case BamlTy.TyOneofCase.Optional:
                return level + 1 <= Limit && Nested(type.Optional.Inner);
            case BamlTy.TyOneofCase.Union:
                return level + 1 <= Limit && AllNested(type.Union.Options);
            case BamlTy.TyOneofCase.Tuple:
                return level + 1 <= Limit && AllNested(type.Tuple.Items);
            case BamlTy.TyOneofCase.Interface:
                return level + 1 <= Limit
                    && AllNested(type.Interface.TypeArgs)
                    && type.Interface.Bindings.All(binding =>
                        level + 2 <= Limit
                        && (binding.Ty is null || TypeFits(binding.Ty, level + 3)));
            case BamlTy.TyOneofCase.Function:
                return level + 1 <= Limit
                    && type.Function.Params.All(parameter =>
                        level + 2 <= Limit
                        && (parameter.Ty is null || TypeFits(parameter.Ty, level + 3)))
                    && Nested(type.Function.Ret)
                    && Nested(type.Function.Throws);
            case BamlTy.TyOneofCase.Future:
                return level + 1 <= Limit && Nested(type.Future.Value) && Nested(type.Future.Error);
            case BamlTy.TyOneofCase.AssociatedTypeProjection:
                return level + 1 <= Limit
                    && Nested(type.AssociatedTypeProjection.Base)
                    && Nested(type.AssociatedTypeProjection.Interface);
            default:
                throw new BamlProtocolException(
                    "The managed bridge cannot measure a type it does not know.",
                    $"BamlTy case {type.TyCase} has no wire depth.");
        }
    }

    private static int MediaDepth(BamlValueMedia media) =>
        media.ValueCase == BamlValueMedia.ValueOneofCase.FileContent ? 1 : 0;

    private static bool PromptFits(BamlValuePromptAst prompt, int level)
    {
        if (level > Limit)
        {
            return false;
        }

        return prompt.ValueCase switch
        {
            BamlValuePromptAst.ValueOneofCase.None => true,
            BamlValuePromptAst.ValueOneofCase.Simple => SimpleFits(prompt.Simple, level + 1),
            BamlValuePromptAst.ValueOneofCase.Message =>
                level + 1 <= Limit
                && (prompt.Message.Content is null || SimpleFits(prompt.Message.Content, level + 2)),
            BamlValuePromptAst.ValueOneofCase.Multiple =>
                level + 1 <= Limit
                && prompt.Multiple.Items.All(item => PromptFits(item, level + 2)),
            _ => throw new BamlProtocolException(
                "The managed bridge cannot measure a prompt it does not know.",
                $"BamlValuePromptAst case {prompt.ValueCase} has no wire depth."),
        };
    }

    private static bool SimpleFits(BamlValuePromptAstSimple simple, int level)
    {
        if (level > Limit)
        {
            return false;
        }

        return simple.ValueCase switch
        {
            BamlValuePromptAstSimple.ValueOneofCase.None
                or BamlValuePromptAstSimple.ValueOneofCase.String => true,
            BamlValuePromptAstSimple.ValueOneofCase.Media =>
                level + 1 + MediaDepth(simple.Media) <= Limit,
            BamlValuePromptAstSimple.ValueOneofCase.Multiple =>
                level + 1 <= Limit
                && simple.Multiple.Items.All(item => SimpleFits(item, level + 2)),
            _ => throw new BamlProtocolException(
                "The managed bridge cannot measure a prompt it does not know.",
                $"BamlValuePromptAstSimple case {simple.ValueCase} has no wire depth."),
        };
    }
}
