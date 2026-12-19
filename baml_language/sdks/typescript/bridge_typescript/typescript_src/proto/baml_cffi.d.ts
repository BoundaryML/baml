import * as $protobuf from "protobufjs";
import Long from "long";
export namespace baml_bridge {

    namespace cffi {

        namespace v1 {

            interface IInboundValue {

                valueType?: (baml_bridge.cffi.v1.IBamlTy|null);

                stringValue?: (string|null);

                intValue?: (number|Long|null);

                floatValue?: (number|null);

                boolValue?: (boolean|null);

                listValue?: (baml_bridge.cffi.v1.IInboundListValue|null);

                mapValue?: (baml_bridge.cffi.v1.IInboundMapValue|null);

                classValue?: (baml_bridge.cffi.v1.IInboundClassValue|null);

                enumValue?: (baml_bridge.cffi.v1.IInboundEnumValue|null);

                handle?: (baml_bridge.cffi.v1.IBamlHandle|null);

                uint8arrayValue?: (Uint8Array|null);

                bigintValue?: (string|null);

                tyValue?: (baml_bridge.cffi.v1.IBamlTy|null);

                mediaValue?: (baml_bridge.cffi.v1.IBamlValueMedia|null);

                promptAstValue?: (baml_bridge.cffi.v1.IBamlValuePromptAst|null);

                jsNumberValue?: (number|null);
            }

            class InboundValue implements IInboundValue {

                constructor(properties?: baml_bridge.cffi.v1.IInboundValue);

                public valueType?: (baml_bridge.cffi.v1.IBamlTy|null);

                public stringValue?: (string|null);

                public intValue?: (number|Long|null);

                public floatValue?: (number|null);

                public boolValue?: (boolean|null);

                public listValue?: (baml_bridge.cffi.v1.IInboundListValue|null);

                public mapValue?: (baml_bridge.cffi.v1.IInboundMapValue|null);

                public classValue?: (baml_bridge.cffi.v1.IInboundClassValue|null);

                public enumValue?: (baml_bridge.cffi.v1.IInboundEnumValue|null);

                public handle?: (baml_bridge.cffi.v1.IBamlHandle|null);

                public uint8arrayValue?: (Uint8Array|null);

                public bigintValue?: (string|null);

                public tyValue?: (baml_bridge.cffi.v1.IBamlTy|null);

                public mediaValue?: (baml_bridge.cffi.v1.IBamlValueMedia|null);

                public promptAstValue?: (baml_bridge.cffi.v1.IBamlValuePromptAst|null);

                public jsNumberValue?: (number|null);

                public value?: ("stringValue"|"intValue"|"floatValue"|"boolValue"|"listValue"|"mapValue"|"classValue"|"enumValue"|"handle"|"uint8arrayValue"|"bigintValue"|"tyValue"|"mediaValue"|"promptAstValue"|"jsNumberValue");

                public static create(properties?: baml_bridge.cffi.v1.IInboundValue): baml_bridge.cffi.v1.InboundValue;

                public static encode(message: baml_bridge.cffi.v1.IInboundValue, writer?: $protobuf.Writer): $protobuf.Writer;

                public static encodeDelimited(message: baml_bridge.cffi.v1.IInboundValue, writer?: $protobuf.Writer): $protobuf.Writer;

                public static decode(reader: ($protobuf.Reader|Uint8Array), length?: number): baml_bridge.cffi.v1.InboundValue;

                public static decodeDelimited(reader: ($protobuf.Reader|Uint8Array)): baml_bridge.cffi.v1.InboundValue;

                public static verify(message: { [k: string]: any }): (string|null);

                public static fromObject(object: { [k: string]: any }): baml_bridge.cffi.v1.InboundValue;

                public static toObject(message: baml_bridge.cffi.v1.InboundValue, options?: $protobuf.IConversionOptions): { [k: string]: any };

                public toJSON(): { [k: string]: any };

                public static getTypeUrl(typeUrlPrefix?: string): string;
            }

            interface IInboundListValue {

                values?: (baml_bridge.cffi.v1.IInboundValue[]|null);
            }

            class InboundListValue implements IInboundListValue {

                constructor(properties?: baml_bridge.cffi.v1.IInboundListValue);

                public values: baml_bridge.cffi.v1.IInboundValue[];

                public static create(properties?: baml_bridge.cffi.v1.IInboundListValue): baml_bridge.cffi.v1.InboundListValue;

                public static encode(message: baml_bridge.cffi.v1.IInboundListValue, writer?: $protobuf.Writer): $protobuf.Writer;

                public static encodeDelimited(message: baml_bridge.cffi.v1.IInboundListValue, writer?: $protobuf.Writer): $protobuf.Writer;

                public static decode(reader: ($protobuf.Reader|Uint8Array), length?: number): baml_bridge.cffi.v1.InboundListValue;

                public static decodeDelimited(reader: ($protobuf.Reader|Uint8Array)): baml_bridge.cffi.v1.InboundListValue;

                public static verify(message: { [k: string]: any }): (string|null);

                public static fromObject(object: { [k: string]: any }): baml_bridge.cffi.v1.InboundListValue;

                public static toObject(message: baml_bridge.cffi.v1.InboundListValue, options?: $protobuf.IConversionOptions): { [k: string]: any };

                public toJSON(): { [k: string]: any };

                public static getTypeUrl(typeUrlPrefix?: string): string;
            }

            interface IInboundMapValue {

                entries?: (baml_bridge.cffi.v1.IInboundMapEntry[]|null);
            }

            class InboundMapValue implements IInboundMapValue {

                constructor(properties?: baml_bridge.cffi.v1.IInboundMapValue);

                public entries: baml_bridge.cffi.v1.IInboundMapEntry[];

                public static create(properties?: baml_bridge.cffi.v1.IInboundMapValue): baml_bridge.cffi.v1.InboundMapValue;

                public static encode(message: baml_bridge.cffi.v1.IInboundMapValue, writer?: $protobuf.Writer): $protobuf.Writer;

                public static encodeDelimited(message: baml_bridge.cffi.v1.IInboundMapValue, writer?: $protobuf.Writer): $protobuf.Writer;

                public static decode(reader: ($protobuf.Reader|Uint8Array), length?: number): baml_bridge.cffi.v1.InboundMapValue;

                public static decodeDelimited(reader: ($protobuf.Reader|Uint8Array)): baml_bridge.cffi.v1.InboundMapValue;

                public static verify(message: { [k: string]: any }): (string|null);

                public static fromObject(object: { [k: string]: any }): baml_bridge.cffi.v1.InboundMapValue;

                public static toObject(message: baml_bridge.cffi.v1.InboundMapValue, options?: $protobuf.IConversionOptions): { [k: string]: any };

                public toJSON(): { [k: string]: any };

                public static getTypeUrl(typeUrlPrefix?: string): string;
            }

            interface IInboundMapEntry {

                stringKey?: (string|null);

                intKey?: (number|Long|null);

                boolKey?: (boolean|null);

                enumKey?: (baml_bridge.cffi.v1.IInboundEnumValue|null);

                value?: (baml_bridge.cffi.v1.IInboundValue|null);
            }

            class InboundMapEntry implements IInboundMapEntry {

                constructor(properties?: baml_bridge.cffi.v1.IInboundMapEntry);

                public stringKey?: (string|null);

                public intKey?: (number|Long|null);

                public boolKey?: (boolean|null);

                public enumKey?: (baml_bridge.cffi.v1.IInboundEnumValue|null);

                public value?: (baml_bridge.cffi.v1.IInboundValue|null);

                public key?: ("stringKey"|"intKey"|"boolKey"|"enumKey");

                public static create(properties?: baml_bridge.cffi.v1.IInboundMapEntry): baml_bridge.cffi.v1.InboundMapEntry;

                public static encode(message: baml_bridge.cffi.v1.IInboundMapEntry, writer?: $protobuf.Writer): $protobuf.Writer;

                public static encodeDelimited(message: baml_bridge.cffi.v1.IInboundMapEntry, writer?: $protobuf.Writer): $protobuf.Writer;

                public static decode(reader: ($protobuf.Reader|Uint8Array), length?: number): baml_bridge.cffi.v1.InboundMapEntry;

                public static decodeDelimited(reader: ($protobuf.Reader|Uint8Array)): baml_bridge.cffi.v1.InboundMapEntry;

                public static verify(message: { [k: string]: any }): (string|null);

                public static fromObject(object: { [k: string]: any }): baml_bridge.cffi.v1.InboundMapEntry;

                public static toObject(message: baml_bridge.cffi.v1.InboundMapEntry, options?: $protobuf.IConversionOptions): { [k: string]: any };

                public toJSON(): { [k: string]: any };

                public static getTypeUrl(typeUrlPrefix?: string): string;
            }

            interface IInboundClassValue {

                fields?: (baml_bridge.cffi.v1.IInboundMapEntry[]|null);
            }

            class InboundClassValue implements IInboundClassValue {

                constructor(properties?: baml_bridge.cffi.v1.IInboundClassValue);

                public fields: baml_bridge.cffi.v1.IInboundMapEntry[];

                public static create(properties?: baml_bridge.cffi.v1.IInboundClassValue): baml_bridge.cffi.v1.InboundClassValue;

                public static encode(message: baml_bridge.cffi.v1.IInboundClassValue, writer?: $protobuf.Writer): $protobuf.Writer;

                public static encodeDelimited(message: baml_bridge.cffi.v1.IInboundClassValue, writer?: $protobuf.Writer): $protobuf.Writer;

                public static decode(reader: ($protobuf.Reader|Uint8Array), length?: number): baml_bridge.cffi.v1.InboundClassValue;

                public static decodeDelimited(reader: ($protobuf.Reader|Uint8Array)): baml_bridge.cffi.v1.InboundClassValue;

                public static verify(message: { [k: string]: any }): (string|null);

                public static fromObject(object: { [k: string]: any }): baml_bridge.cffi.v1.InboundClassValue;

                public static toObject(message: baml_bridge.cffi.v1.InboundClassValue, options?: $protobuf.IConversionOptions): { [k: string]: any };

                public toJSON(): { [k: string]: any };

                public static getTypeUrl(typeUrlPrefix?: string): string;
            }

            interface IInboundEnumValue {

                name?: (string|null);

                value?: (string|null);
            }

            class InboundEnumValue implements IInboundEnumValue {

                constructor(properties?: baml_bridge.cffi.v1.IInboundEnumValue);

                public name: string;

                public value: string;

                public static create(properties?: baml_bridge.cffi.v1.IInboundEnumValue): baml_bridge.cffi.v1.InboundEnumValue;

                public static encode(message: baml_bridge.cffi.v1.IInboundEnumValue, writer?: $protobuf.Writer): $protobuf.Writer;

                public static encodeDelimited(message: baml_bridge.cffi.v1.IInboundEnumValue, writer?: $protobuf.Writer): $protobuf.Writer;

                public static decode(reader: ($protobuf.Reader|Uint8Array), length?: number): baml_bridge.cffi.v1.InboundEnumValue;

                public static decodeDelimited(reader: ($protobuf.Reader|Uint8Array)): baml_bridge.cffi.v1.InboundEnumValue;

                public static verify(message: { [k: string]: any }): (string|null);

                public static fromObject(object: { [k: string]: any }): baml_bridge.cffi.v1.InboundEnumValue;

                public static toObject(message: baml_bridge.cffi.v1.InboundEnumValue, options?: $protobuf.IConversionOptions): { [k: string]: any };

                public toJSON(): { [k: string]: any };

                public static getTypeUrl(typeUrlPrefix?: string): string;
            }

            interface IBamlTyArg {

                typeVar?: (string|null);

                typeValue?: (baml_bridge.cffi.v1.IBamlTy|null);
            }

            class BamlTyArg implements IBamlTyArg {

                constructor(properties?: baml_bridge.cffi.v1.IBamlTyArg);

                public typeVar: string;

                public typeValue?: (baml_bridge.cffi.v1.IBamlTy|null);

                public static create(properties?: baml_bridge.cffi.v1.IBamlTyArg): baml_bridge.cffi.v1.BamlTyArg;

                public static encode(message: baml_bridge.cffi.v1.IBamlTyArg, writer?: $protobuf.Writer): $protobuf.Writer;

                public static encodeDelimited(message: baml_bridge.cffi.v1.IBamlTyArg, writer?: $protobuf.Writer): $protobuf.Writer;

                public static decode(reader: ($protobuf.Reader|Uint8Array), length?: number): baml_bridge.cffi.v1.BamlTyArg;

                public static decodeDelimited(reader: ($protobuf.Reader|Uint8Array)): baml_bridge.cffi.v1.BamlTyArg;

                public static verify(message: { [k: string]: any }): (string|null);

                public static fromObject(object: { [k: string]: any }): baml_bridge.cffi.v1.BamlTyArg;

                public static toObject(message: baml_bridge.cffi.v1.BamlTyArg, options?: $protobuf.IConversionOptions): { [k: string]: any };

                public toJSON(): { [k: string]: any };

                public static getTypeUrl(typeUrlPrefix?: string): string;
            }

            interface ICallFunctionArgs {

                kwargs?: (baml_bridge.cffi.v1.IInboundMapEntry[]|null);

                callId?: (number|Long|null);

                typeArgs?: (baml_bridge.cffi.v1.IBamlTyArg[]|null);

                functionName?: (string|null);

                functionHandle?: (number|Long|null);

                invocation?: (baml_bridge.cffi.v1.IInvocationOptions|null);
            }

            class CallFunctionArgs implements ICallFunctionArgs {

                constructor(properties?: baml_bridge.cffi.v1.ICallFunctionArgs);

                public kwargs: baml_bridge.cffi.v1.IInboundMapEntry[];

                public callId: (number|Long);

                public typeArgs: baml_bridge.cffi.v1.IBamlTyArg[];

                public functionName?: (string|null);

                public functionHandle?: (number|Long|null);

                public invocation?: (baml_bridge.cffi.v1.IInvocationOptions|null);

                public callTarget?: ("functionName"|"functionHandle");

                public static create(properties?: baml_bridge.cffi.v1.ICallFunctionArgs): baml_bridge.cffi.v1.CallFunctionArgs;

                public static encode(message: baml_bridge.cffi.v1.ICallFunctionArgs, writer?: $protobuf.Writer): $protobuf.Writer;

                public static encodeDelimited(message: baml_bridge.cffi.v1.ICallFunctionArgs, writer?: $protobuf.Writer): $protobuf.Writer;

                public static decode(reader: ($protobuf.Reader|Uint8Array), length?: number): baml_bridge.cffi.v1.CallFunctionArgs;

                public static decodeDelimited(reader: ($protobuf.Reader|Uint8Array)): baml_bridge.cffi.v1.CallFunctionArgs;

                public static verify(message: { [k: string]: any }): (string|null);

                public static fromObject(object: { [k: string]: any }): baml_bridge.cffi.v1.CallFunctionArgs;

                public static toObject(message: baml_bridge.cffi.v1.CallFunctionArgs, options?: $protobuf.IConversionOptions): { [k: string]: any };

                public toJSON(): { [k: string]: any };

                public static getTypeUrl(typeUrlPrefix?: string): string;
            }

            interface IInvocationOptions {

                trace?: (baml_bridge.cffi.v1.ITraceSelection|null);

                cancel?: (baml_bridge.cffi.v1.IInboundValue|null);

                deadlineNs?: (number|Long|null);

                inheritedState?: (number|Long|null);

                hostEnvironment?: (number|Long|null);
            }

            class InvocationOptions implements IInvocationOptions {

                constructor(properties?: baml_bridge.cffi.v1.IInvocationOptions);

                public trace?: (baml_bridge.cffi.v1.ITraceSelection|null);

                public cancel?: (baml_bridge.cffi.v1.IInboundValue|null);

                public deadlineNs?: (number|Long|null);

                public inheritedState: (number|Long);

                public hostEnvironment: (number|Long);

                public static create(properties?: baml_bridge.cffi.v1.IInvocationOptions): baml_bridge.cffi.v1.InvocationOptions;

                public static encode(message: baml_bridge.cffi.v1.IInvocationOptions, writer?: $protobuf.Writer): $protobuf.Writer;

                public static encodeDelimited(message: baml_bridge.cffi.v1.IInvocationOptions, writer?: $protobuf.Writer): $protobuf.Writer;

                public static decode(reader: ($protobuf.Reader|Uint8Array), length?: number): baml_bridge.cffi.v1.InvocationOptions;

                public static decodeDelimited(reader: ($protobuf.Reader|Uint8Array)): baml_bridge.cffi.v1.InvocationOptions;

                public static verify(message: { [k: string]: any }): (string|null);

                public static fromObject(object: { [k: string]: any }): baml_bridge.cffi.v1.InvocationOptions;

                public static toObject(message: baml_bridge.cffi.v1.InvocationOptions, options?: $protobuf.IConversionOptions): { [k: string]: any };

                public toJSON(): { [k: string]: any };

                public static getTypeUrl(typeUrlPrefix?: string): string;
            }

            interface ITraceSelection {

                options?: (baml_bridge.cffi.v1.ITraceOptions|null);

                reservation?: (number|Long|null);
            }

            class TraceSelection implements ITraceSelection {

                constructor(properties?: baml_bridge.cffi.v1.ITraceSelection);

                public options?: (baml_bridge.cffi.v1.ITraceOptions|null);

                public reservation?: (number|Long|null);

                public selection?: ("options"|"reservation");

                public static create(properties?: baml_bridge.cffi.v1.ITraceSelection): baml_bridge.cffi.v1.TraceSelection;

                public static encode(message: baml_bridge.cffi.v1.ITraceSelection, writer?: $protobuf.Writer): $protobuf.Writer;

                public static encodeDelimited(message: baml_bridge.cffi.v1.ITraceSelection, writer?: $protobuf.Writer): $protobuf.Writer;

                public static decode(reader: ($protobuf.Reader|Uint8Array), length?: number): baml_bridge.cffi.v1.TraceSelection;

                public static decodeDelimited(reader: ($protobuf.Reader|Uint8Array)): baml_bridge.cffi.v1.TraceSelection;

                public static verify(message: { [k: string]: any }): (string|null);

                public static fromObject(object: { [k: string]: any }): baml_bridge.cffi.v1.TraceSelection;

                public static toObject(message: baml_bridge.cffi.v1.TraceSelection, options?: $protobuf.IConversionOptions): { [k: string]: any };

                public toJSON(): { [k: string]: any };

                public static getTypeUrl(typeUrlPrefix?: string): string;
            }

            interface ITraceOptions {

                mode?: (baml_bridge.cffi.v1.TraceMode|null);

                inputs?: (boolean|null);

                output?: (boolean|null);

                error?: (boolean|null);

                distinctId?: (string|null);

                metadata?: ({ [k: string]: baml_bridge.cffi.v1.ITraceMetadataValue }|null);
            }

            class TraceOptions implements ITraceOptions {

                constructor(properties?: baml_bridge.cffi.v1.ITraceOptions);

                public mode?: (baml_bridge.cffi.v1.TraceMode|null);

                public inputs?: (boolean|null);

                public output?: (boolean|null);

                public error?: (boolean|null);

                public distinctId?: (string|null);

                public metadata: { [k: string]: baml_bridge.cffi.v1.ITraceMetadataValue };

                public static create(properties?: baml_bridge.cffi.v1.ITraceOptions): baml_bridge.cffi.v1.TraceOptions;

                public static encode(message: baml_bridge.cffi.v1.ITraceOptions, writer?: $protobuf.Writer): $protobuf.Writer;

                public static encodeDelimited(message: baml_bridge.cffi.v1.ITraceOptions, writer?: $protobuf.Writer): $protobuf.Writer;

                public static decode(reader: ($protobuf.Reader|Uint8Array), length?: number): baml_bridge.cffi.v1.TraceOptions;

                public static decodeDelimited(reader: ($protobuf.Reader|Uint8Array)): baml_bridge.cffi.v1.TraceOptions;

                public static verify(message: { [k: string]: any }): (string|null);

                public static fromObject(object: { [k: string]: any }): baml_bridge.cffi.v1.TraceOptions;

                public static toObject(message: baml_bridge.cffi.v1.TraceOptions, options?: $protobuf.IConversionOptions): { [k: string]: any };

                public toJSON(): { [k: string]: any };

                public static getTypeUrl(typeUrlPrefix?: string): string;
            }

            enum TraceMode {
                TRACE_MODE_UNSPECIFIED = 0,
                TRACE_MODE_HIDDEN = 1,
                TRACE_MODE_TIMING = 2,
                TRACE_MODE_SPAN = 3
            }

            interface ITraceMetadataValue {

                stringValue?: (string|null);

                intValue?: (number|Long|null);

                floatValue?: (number|null);

                boolValue?: (boolean|null);

                remove?: (boolean|null);
            }

            class TraceMetadataValue implements ITraceMetadataValue {

                constructor(properties?: baml_bridge.cffi.v1.ITraceMetadataValue);

                public stringValue?: (string|null);

                public intValue?: (number|Long|null);

                public floatValue?: (number|null);

                public boolValue?: (boolean|null);

                public remove?: (boolean|null);

                public value?: ("stringValue"|"intValue"|"floatValue"|"boolValue"|"remove");

                public static create(properties?: baml_bridge.cffi.v1.ITraceMetadataValue): baml_bridge.cffi.v1.TraceMetadataValue;

                public static encode(message: baml_bridge.cffi.v1.ITraceMetadataValue, writer?: $protobuf.Writer): $protobuf.Writer;

                public static encodeDelimited(message: baml_bridge.cffi.v1.ITraceMetadataValue, writer?: $protobuf.Writer): $protobuf.Writer;

                public static decode(reader: ($protobuf.Reader|Uint8Array), length?: number): baml_bridge.cffi.v1.TraceMetadataValue;

                public static decodeDelimited(reader: ($protobuf.Reader|Uint8Array)): baml_bridge.cffi.v1.TraceMetadataValue;

                public static verify(message: { [k: string]: any }): (string|null);

                public static fromObject(object: { [k: string]: any }): baml_bridge.cffi.v1.TraceMetadataValue;

                public static toObject(message: baml_bridge.cffi.v1.TraceMetadataValue, options?: $protobuf.IConversionOptions): { [k: string]: any };

                public toJSON(): { [k: string]: any };

                public static getTypeUrl(typeUrlPrefix?: string): string;
            }

            interface ICallAck {

                error?: (string|null);
            }

            class CallAck implements ICallAck {

                constructor(properties?: baml_bridge.cffi.v1.ICallAck);

                public error?: (string|null);

                public response?: "error";

                public static create(properties?: baml_bridge.cffi.v1.ICallAck): baml_bridge.cffi.v1.CallAck;

                public static encode(message: baml_bridge.cffi.v1.ICallAck, writer?: $protobuf.Writer): $protobuf.Writer;

                public static encodeDelimited(message: baml_bridge.cffi.v1.ICallAck, writer?: $protobuf.Writer): $protobuf.Writer;

                public static decode(reader: ($protobuf.Reader|Uint8Array), length?: number): baml_bridge.cffi.v1.CallAck;

                public static decodeDelimited(reader: ($protobuf.Reader|Uint8Array)): baml_bridge.cffi.v1.CallAck;

                public static verify(message: { [k: string]: any }): (string|null);

                public static fromObject(object: { [k: string]: any }): baml_bridge.cffi.v1.CallAck;

                public static toObject(message: baml_bridge.cffi.v1.CallAck, options?: $protobuf.IConversionOptions): { [k: string]: any };

                public toJSON(): { [k: string]: any };

                public static getTypeUrl(typeUrlPrefix?: string): string;
            }

            interface IHostCallCompletion {

                returned?: (baml_bridge.cffi.v1.IInboundValue|null);

                thrown?: (baml_bridge.cffi.v1.IInboundValue|null);

                raised?: (baml_bridge.cffi.v1.IHostException|null);

                contractViolation?: (string|null);

                bridgeFailure?: (string|null);
            }

            class HostCallCompletion implements IHostCallCompletion {

                constructor(properties?: baml_bridge.cffi.v1.IHostCallCompletion);

                public returned?: (baml_bridge.cffi.v1.IInboundValue|null);

                public thrown?: (baml_bridge.cffi.v1.IInboundValue|null);

                public raised?: (baml_bridge.cffi.v1.IHostException|null);

                public contractViolation?: (string|null);

                public bridgeFailure?: (string|null);

                public outcome?: ("returned"|"thrown"|"raised"|"contractViolation"|"bridgeFailure");

                public static create(properties?: baml_bridge.cffi.v1.IHostCallCompletion): baml_bridge.cffi.v1.HostCallCompletion;

                public static encode(message: baml_bridge.cffi.v1.IHostCallCompletion, writer?: $protobuf.Writer): $protobuf.Writer;

                public static encodeDelimited(message: baml_bridge.cffi.v1.IHostCallCompletion, writer?: $protobuf.Writer): $protobuf.Writer;

                public static decode(reader: ($protobuf.Reader|Uint8Array), length?: number): baml_bridge.cffi.v1.HostCallCompletion;

                public static decodeDelimited(reader: ($protobuf.Reader|Uint8Array)): baml_bridge.cffi.v1.HostCallCompletion;

                public static verify(message: { [k: string]: any }): (string|null);

                public static fromObject(object: { [k: string]: any }): baml_bridge.cffi.v1.HostCallCompletion;

                public static toObject(message: baml_bridge.cffi.v1.HostCallCompletion, options?: $protobuf.IConversionOptions): { [k: string]: any };

                public toJSON(): { [k: string]: any };

                public static getTypeUrl(typeUrlPrefix?: string): string;
            }

            interface IHostException {

                message?: (string|null);

                className?: (string|null);

                language?: (string|null);

                traceback?: (string|null);

                handle?: (number|Long|null);
            }

            class HostException implements IHostException {

                constructor(properties?: baml_bridge.cffi.v1.IHostException);

                public message: string;

                public className: string;

                public language: string;

                public traceback?: (string|null);

                public handle: (number|Long);

                public static create(properties?: baml_bridge.cffi.v1.IHostException): baml_bridge.cffi.v1.HostException;

                public static encode(message: baml_bridge.cffi.v1.IHostException, writer?: $protobuf.Writer): $protobuf.Writer;

                public static encodeDelimited(message: baml_bridge.cffi.v1.IHostException, writer?: $protobuf.Writer): $protobuf.Writer;

                public static decode(reader: ($protobuf.Reader|Uint8Array), length?: number): baml_bridge.cffi.v1.HostException;

                public static decodeDelimited(reader: ($protobuf.Reader|Uint8Array)): baml_bridge.cffi.v1.HostException;

                public static verify(message: { [k: string]: any }): (string|null);

                public static fromObject(object: { [k: string]: any }): baml_bridge.cffi.v1.HostException;

                public static toObject(message: baml_bridge.cffi.v1.HostException, options?: $protobuf.IConversionOptions): { [k: string]: any };

                public toJSON(): { [k: string]: any };

                public static getTypeUrl(typeUrlPrefix?: string): string;
            }

            enum BamlHandleType {
                HANDLE_UNSPECIFIED = 0,
                UNTAGGED_BEX_HEAP = 2,
                FUNCTION_REF = 5,
                ADT_MEDIA_IMAGE = 6,
                ADT_MEDIA_AUDIO = 7,
                ADT_MEDIA_VIDEO = 8,
                ADT_MEDIA_PDF = 9,
                ADT_PROMPT_AST = 11,
                ADT_TAGGED_HEAP_HANDLE = 14,
                HOST_VALUE_CALLABLE = 15,
                HOST_VALUE_OPAQUE = 16,
                ADT_FUNCTION_SPEC = 17,
                ADT_RUNTIME_VALUE = 18,
                INVOCATION_STATE = 19,
                TRACE_RESERVATION = 20,
                HOST_VALUE_PIN = 21
            }

            interface IBamlHandle {

                key?: (number|Long|null);

                handleType?: (baml_bridge.cffi.v1.BamlHandleType|null);
            }

            class BamlHandle implements IBamlHandle {

                constructor(properties?: baml_bridge.cffi.v1.IBamlHandle);

                public key: (number|Long);

                public handleType: baml_bridge.cffi.v1.BamlHandleType;

                public static create(properties?: baml_bridge.cffi.v1.IBamlHandle): baml_bridge.cffi.v1.BamlHandle;

                public static encode(message: baml_bridge.cffi.v1.IBamlHandle, writer?: $protobuf.Writer): $protobuf.Writer;

                public static encodeDelimited(message: baml_bridge.cffi.v1.IBamlHandle, writer?: $protobuf.Writer): $protobuf.Writer;

                public static decode(reader: ($protobuf.Reader|Uint8Array), length?: number): baml_bridge.cffi.v1.BamlHandle;

                public static decodeDelimited(reader: ($protobuf.Reader|Uint8Array)): baml_bridge.cffi.v1.BamlHandle;

                public static verify(message: { [k: string]: any }): (string|null);

                public static fromObject(object: { [k: string]: any }): baml_bridge.cffi.v1.BamlHandle;

                public static toObject(message: baml_bridge.cffi.v1.BamlHandle, options?: $protobuf.IConversionOptions): { [k: string]: any };

                public toJSON(): { [k: string]: any };

                public static getTypeUrl(typeUrlPrefix?: string): string;
            }

            interface IBamlTy {

                primitive?: (baml_bridge.cffi.v1.IBamlTyPrimitive|null);

                classTy?: (baml_bridge.cffi.v1.IBamlTyClass|null);

                "enum"?: (baml_bridge.cffi.v1.IBamlTyEnum|null);

                list?: (baml_bridge.cffi.v1.IBamlTyList|null);

                map?: (baml_bridge.cffi.v1.IBamlTyMap|null);

                optional?: (baml_bridge.cffi.v1.IBamlTyOptional|null);

                union?: (baml_bridge.cffi.v1.IBamlTyUnion|null);

                literal?: (baml_bridge.cffi.v1.IBamlTyLiteral|null);

                typeAlias?: (baml_bridge.cffi.v1.IBamlTyTypeAlias|null);

                unknown?: (baml_bridge.cffi.v1.IBamlTyUnknown|null);

                media?: (baml_bridge.cffi.v1.IBamlTyMedia|null);

                "interface"?: (baml_bridge.cffi.v1.IBamlTyInterface|null);

                enumVariant?: (baml_bridge.cffi.v1.IBamlTyEnumVariant|null);

                "function"?: (baml_bridge.cffi.v1.IBamlTyFunction|null);

                future?: (baml_bridge.cffi.v1.IBamlTyFuture|null);

                metaType?: (baml_bridge.cffi.v1.IBamlTyMetaType|null);

                resource?: (baml_bridge.cffi.v1.IBamlTyResource|null);

                promptAst?: (baml_bridge.cffi.v1.IBamlTyPromptAst|null);

                typeVar?: (baml_bridge.cffi.v1.IBamlTyTypeVar|null);

                associatedTypeProjection?: (baml_bridge.cffi.v1.IBamlTyAssociatedTypeProjection|null);

                never?: (baml_bridge.cffi.v1.IBamlTyNever|null);

                tuple?: (baml_bridge.cffi.v1.IBamlTyTuple|null);
            }

            class BamlTy implements IBamlTy {

                constructor(properties?: baml_bridge.cffi.v1.IBamlTy);

                public primitive?: (baml_bridge.cffi.v1.IBamlTyPrimitive|null);

                public classTy?: (baml_bridge.cffi.v1.IBamlTyClass|null);

                public enum?: (baml_bridge.cffi.v1.IBamlTyEnum|null);

                public list?: (baml_bridge.cffi.v1.IBamlTyList|null);

                public map?: (baml_bridge.cffi.v1.IBamlTyMap|null);

                public optional?: (baml_bridge.cffi.v1.IBamlTyOptional|null);

                public union?: (baml_bridge.cffi.v1.IBamlTyUnion|null);

                public literal?: (baml_bridge.cffi.v1.IBamlTyLiteral|null);

                public typeAlias?: (baml_bridge.cffi.v1.IBamlTyTypeAlias|null);

                public unknown?: (baml_bridge.cffi.v1.IBamlTyUnknown|null);

                public media?: (baml_bridge.cffi.v1.IBamlTyMedia|null);

                public interface?: (baml_bridge.cffi.v1.IBamlTyInterface|null);

                public enumVariant?: (baml_bridge.cffi.v1.IBamlTyEnumVariant|null);

                public function?: (baml_bridge.cffi.v1.IBamlTyFunction|null);

                public future?: (baml_bridge.cffi.v1.IBamlTyFuture|null);

                public metaType?: (baml_bridge.cffi.v1.IBamlTyMetaType|null);

                public resource?: (baml_bridge.cffi.v1.IBamlTyResource|null);

                public promptAst?: (baml_bridge.cffi.v1.IBamlTyPromptAst|null);

                public typeVar?: (baml_bridge.cffi.v1.IBamlTyTypeVar|null);

                public associatedTypeProjection?: (baml_bridge.cffi.v1.IBamlTyAssociatedTypeProjection|null);

                public never?: (baml_bridge.cffi.v1.IBamlTyNever|null);

                public tuple?: (baml_bridge.cffi.v1.IBamlTyTuple|null);

                public ty?: ("primitive"|"classTy"|"enum"|"list"|"map"|"optional"|"union"|"literal"|"typeAlias"|"unknown"|"media"|"interface"|"enumVariant"|"Function"|"future"|"metaType"|"resource"|"promptAst"|"typeVar"|"associatedTypeProjection"|"never"|"tuple");

                public static create(properties?: baml_bridge.cffi.v1.IBamlTy): baml_bridge.cffi.v1.BamlTy;

                public static encode(message: baml_bridge.cffi.v1.IBamlTy, writer?: $protobuf.Writer): $protobuf.Writer;

                public static encodeDelimited(message: baml_bridge.cffi.v1.IBamlTy, writer?: $protobuf.Writer): $protobuf.Writer;

                public static decode(reader: ($protobuf.Reader|Uint8Array), length?: number): baml_bridge.cffi.v1.BamlTy;

                public static decodeDelimited(reader: ($protobuf.Reader|Uint8Array)): baml_bridge.cffi.v1.BamlTy;

                public static verify(message: { [k: string]: any }): (string|null);

                public static fromObject(object: { [k: string]: any }): baml_bridge.cffi.v1.BamlTy;

                public static toObject(message: baml_bridge.cffi.v1.BamlTy, options?: $protobuf.IConversionOptions): { [k: string]: any };

                public toJSON(): { [k: string]: any };

                public static getTypeUrl(typeUrlPrefix?: string): string;
            }

            enum BamlTyPrimitiveKind {
                BAML_TY_PRIMITIVE_UNSPECIFIED = 0,
                BAML_TY_PRIMITIVE_STRING = 1,
                BAML_TY_PRIMITIVE_INT = 2,
                BAML_TY_PRIMITIVE_FLOAT = 3,
                BAML_TY_PRIMITIVE_BOOL = 4,
                BAML_TY_PRIMITIVE_NULL = 5,
                BAML_TY_PRIMITIVE_BYTES = 6,
                BAML_TY_PRIMITIVE_BIGINT = 7
            }

            interface IBamlTyPrimitive {

                kind?: (baml_bridge.cffi.v1.BamlTyPrimitiveKind|null);
            }

            class BamlTyPrimitive implements IBamlTyPrimitive {

                constructor(properties?: baml_bridge.cffi.v1.IBamlTyPrimitive);

                public kind: baml_bridge.cffi.v1.BamlTyPrimitiveKind;

                public static create(properties?: baml_bridge.cffi.v1.IBamlTyPrimitive): baml_bridge.cffi.v1.BamlTyPrimitive;

                public static encode(message: baml_bridge.cffi.v1.IBamlTyPrimitive, writer?: $protobuf.Writer): $protobuf.Writer;

                public static encodeDelimited(message: baml_bridge.cffi.v1.IBamlTyPrimitive, writer?: $protobuf.Writer): $protobuf.Writer;

                public static decode(reader: ($protobuf.Reader|Uint8Array), length?: number): baml_bridge.cffi.v1.BamlTyPrimitive;

                public static decodeDelimited(reader: ($protobuf.Reader|Uint8Array)): baml_bridge.cffi.v1.BamlTyPrimitive;

                public static verify(message: { [k: string]: any }): (string|null);

                public static fromObject(object: { [k: string]: any }): baml_bridge.cffi.v1.BamlTyPrimitive;

                public static toObject(message: baml_bridge.cffi.v1.BamlTyPrimitive, options?: $protobuf.IConversionOptions): { [k: string]: any };

                public toJSON(): { [k: string]: any };

                public static getTypeUrl(typeUrlPrefix?: string): string;
            }

            interface IBamlTyClass {

                name?: (string|null);

                live?: (number|Long|null);

                anonymousLabel?: (string|null);

                typeArgs?: (baml_bridge.cffi.v1.IBamlTy[]|null);
            }

            class BamlTyClass implements IBamlTyClass {

                constructor(properties?: baml_bridge.cffi.v1.IBamlTyClass);

                public name?: (string|null);

                public live?: (number|Long|null);

                public anonymousLabel?: (string|null);

                public typeArgs: baml_bridge.cffi.v1.IBamlTy[];

                public head?: ("name"|"live"|"anonymousLabel");

                public static create(properties?: baml_bridge.cffi.v1.IBamlTyClass): baml_bridge.cffi.v1.BamlTyClass;

                public static encode(message: baml_bridge.cffi.v1.IBamlTyClass, writer?: $protobuf.Writer): $protobuf.Writer;

                public static encodeDelimited(message: baml_bridge.cffi.v1.IBamlTyClass, writer?: $protobuf.Writer): $protobuf.Writer;

                public static decode(reader: ($protobuf.Reader|Uint8Array), length?: number): baml_bridge.cffi.v1.BamlTyClass;

                public static decodeDelimited(reader: ($protobuf.Reader|Uint8Array)): baml_bridge.cffi.v1.BamlTyClass;

                public static verify(message: { [k: string]: any }): (string|null);

                public static fromObject(object: { [k: string]: any }): baml_bridge.cffi.v1.BamlTyClass;

                public static toObject(message: baml_bridge.cffi.v1.BamlTyClass, options?: $protobuf.IConversionOptions): { [k: string]: any };

                public toJSON(): { [k: string]: any };

                public static getTypeUrl(typeUrlPrefix?: string): string;
            }

            interface IBamlTyTypeAlias {

                name?: (string|null);

                live?: (number|Long|null);

                anonymousLabel?: (string|null);

                typeArgs?: (baml_bridge.cffi.v1.IBamlTy[]|null);
            }

            class BamlTyTypeAlias implements IBamlTyTypeAlias {

                constructor(properties?: baml_bridge.cffi.v1.IBamlTyTypeAlias);

                public name?: (string|null);

                public live?: (number|Long|null);

                public anonymousLabel?: (string|null);

                public typeArgs: baml_bridge.cffi.v1.IBamlTy[];

                public head?: ("name"|"live"|"anonymousLabel");

                public static create(properties?: baml_bridge.cffi.v1.IBamlTyTypeAlias): baml_bridge.cffi.v1.BamlTyTypeAlias;

                public static encode(message: baml_bridge.cffi.v1.IBamlTyTypeAlias, writer?: $protobuf.Writer): $protobuf.Writer;

                public static encodeDelimited(message: baml_bridge.cffi.v1.IBamlTyTypeAlias, writer?: $protobuf.Writer): $protobuf.Writer;

                public static decode(reader: ($protobuf.Reader|Uint8Array), length?: number): baml_bridge.cffi.v1.BamlTyTypeAlias;

                public static decodeDelimited(reader: ($protobuf.Reader|Uint8Array)): baml_bridge.cffi.v1.BamlTyTypeAlias;

                public static verify(message: { [k: string]: any }): (string|null);

                public static fromObject(object: { [k: string]: any }): baml_bridge.cffi.v1.BamlTyTypeAlias;

                public static toObject(message: baml_bridge.cffi.v1.BamlTyTypeAlias, options?: $protobuf.IConversionOptions): { [k: string]: any };

                public toJSON(): { [k: string]: any };

                public static getTypeUrl(typeUrlPrefix?: string): string;
            }

            interface IBamlTyEnum {

                name?: (string|null);

                live?: (number|Long|null);

                anonymousLabel?: (string|null);
            }

            class BamlTyEnum implements IBamlTyEnum {

                constructor(properties?: baml_bridge.cffi.v1.IBamlTyEnum);

                public name?: (string|null);

                public live?: (number|Long|null);

                public anonymousLabel?: (string|null);

                public head?: ("name"|"live"|"anonymousLabel");

                public static create(properties?: baml_bridge.cffi.v1.IBamlTyEnum): baml_bridge.cffi.v1.BamlTyEnum;

                public static encode(message: baml_bridge.cffi.v1.IBamlTyEnum, writer?: $protobuf.Writer): $protobuf.Writer;

                public static encodeDelimited(message: baml_bridge.cffi.v1.IBamlTyEnum, writer?: $protobuf.Writer): $protobuf.Writer;

                public static decode(reader: ($protobuf.Reader|Uint8Array), length?: number): baml_bridge.cffi.v1.BamlTyEnum;

                public static decodeDelimited(reader: ($protobuf.Reader|Uint8Array)): baml_bridge.cffi.v1.BamlTyEnum;

                public static verify(message: { [k: string]: any }): (string|null);

                public static fromObject(object: { [k: string]: any }): baml_bridge.cffi.v1.BamlTyEnum;

                public static toObject(message: baml_bridge.cffi.v1.BamlTyEnum, options?: $protobuf.IConversionOptions): { [k: string]: any };

                public toJSON(): { [k: string]: any };

                public static getTypeUrl(typeUrlPrefix?: string): string;
            }

            interface IBamlTyList {

                item?: (baml_bridge.cffi.v1.IBamlTy|null);
            }

            class BamlTyList implements IBamlTyList {

                constructor(properties?: baml_bridge.cffi.v1.IBamlTyList);

                public item?: (baml_bridge.cffi.v1.IBamlTy|null);

                public static create(properties?: baml_bridge.cffi.v1.IBamlTyList): baml_bridge.cffi.v1.BamlTyList;

                public static encode(message: baml_bridge.cffi.v1.IBamlTyList, writer?: $protobuf.Writer): $protobuf.Writer;

                public static encodeDelimited(message: baml_bridge.cffi.v1.IBamlTyList, writer?: $protobuf.Writer): $protobuf.Writer;

                public static decode(reader: ($protobuf.Reader|Uint8Array), length?: number): baml_bridge.cffi.v1.BamlTyList;

                public static decodeDelimited(reader: ($protobuf.Reader|Uint8Array)): baml_bridge.cffi.v1.BamlTyList;

                public static verify(message: { [k: string]: any }): (string|null);

                public static fromObject(object: { [k: string]: any }): baml_bridge.cffi.v1.BamlTyList;

                public static toObject(message: baml_bridge.cffi.v1.BamlTyList, options?: $protobuf.IConversionOptions): { [k: string]: any };

                public toJSON(): { [k: string]: any };

                public static getTypeUrl(typeUrlPrefix?: string): string;
            }

            interface IBamlTyMap {

                key?: (baml_bridge.cffi.v1.IBamlTy|null);

                value?: (baml_bridge.cffi.v1.IBamlTy|null);
            }

            class BamlTyMap implements IBamlTyMap {

                constructor(properties?: baml_bridge.cffi.v1.IBamlTyMap);

                public key?: (baml_bridge.cffi.v1.IBamlTy|null);

                public value?: (baml_bridge.cffi.v1.IBamlTy|null);

                public static create(properties?: baml_bridge.cffi.v1.IBamlTyMap): baml_bridge.cffi.v1.BamlTyMap;

                public static encode(message: baml_bridge.cffi.v1.IBamlTyMap, writer?: $protobuf.Writer): $protobuf.Writer;

                public static encodeDelimited(message: baml_bridge.cffi.v1.IBamlTyMap, writer?: $protobuf.Writer): $protobuf.Writer;

                public static decode(reader: ($protobuf.Reader|Uint8Array), length?: number): baml_bridge.cffi.v1.BamlTyMap;

                public static decodeDelimited(reader: ($protobuf.Reader|Uint8Array)): baml_bridge.cffi.v1.BamlTyMap;

                public static verify(message: { [k: string]: any }): (string|null);

                public static fromObject(object: { [k: string]: any }): baml_bridge.cffi.v1.BamlTyMap;

                public static toObject(message: baml_bridge.cffi.v1.BamlTyMap, options?: $protobuf.IConversionOptions): { [k: string]: any };

                public toJSON(): { [k: string]: any };

                public static getTypeUrl(typeUrlPrefix?: string): string;
            }

            interface IBamlTyOptional {

                inner?: (baml_bridge.cffi.v1.IBamlTy|null);
            }

            class BamlTyOptional implements IBamlTyOptional {

                constructor(properties?: baml_bridge.cffi.v1.IBamlTyOptional);

                public inner?: (baml_bridge.cffi.v1.IBamlTy|null);

                public static create(properties?: baml_bridge.cffi.v1.IBamlTyOptional): baml_bridge.cffi.v1.BamlTyOptional;

                public static encode(message: baml_bridge.cffi.v1.IBamlTyOptional, writer?: $protobuf.Writer): $protobuf.Writer;

                public static encodeDelimited(message: baml_bridge.cffi.v1.IBamlTyOptional, writer?: $protobuf.Writer): $protobuf.Writer;

                public static decode(reader: ($protobuf.Reader|Uint8Array), length?: number): baml_bridge.cffi.v1.BamlTyOptional;

                public static decodeDelimited(reader: ($protobuf.Reader|Uint8Array)): baml_bridge.cffi.v1.BamlTyOptional;

                public static verify(message: { [k: string]: any }): (string|null);

                public static fromObject(object: { [k: string]: any }): baml_bridge.cffi.v1.BamlTyOptional;

                public static toObject(message: baml_bridge.cffi.v1.BamlTyOptional, options?: $protobuf.IConversionOptions): { [k: string]: any };

                public toJSON(): { [k: string]: any };

                public static getTypeUrl(typeUrlPrefix?: string): string;
            }

            interface IBamlTyUnion {

                options?: (baml_bridge.cffi.v1.IBamlTy[]|null);
            }

            class BamlTyUnion implements IBamlTyUnion {

                constructor(properties?: baml_bridge.cffi.v1.IBamlTyUnion);

                public options: baml_bridge.cffi.v1.IBamlTy[];

                public static create(properties?: baml_bridge.cffi.v1.IBamlTyUnion): baml_bridge.cffi.v1.BamlTyUnion;

                public static encode(message: baml_bridge.cffi.v1.IBamlTyUnion, writer?: $protobuf.Writer): $protobuf.Writer;

                public static encodeDelimited(message: baml_bridge.cffi.v1.IBamlTyUnion, writer?: $protobuf.Writer): $protobuf.Writer;

                public static decode(reader: ($protobuf.Reader|Uint8Array), length?: number): baml_bridge.cffi.v1.BamlTyUnion;

                public static decodeDelimited(reader: ($protobuf.Reader|Uint8Array)): baml_bridge.cffi.v1.BamlTyUnion;

                public static verify(message: { [k: string]: any }): (string|null);

                public static fromObject(object: { [k: string]: any }): baml_bridge.cffi.v1.BamlTyUnion;

                public static toObject(message: baml_bridge.cffi.v1.BamlTyUnion, options?: $protobuf.IConversionOptions): { [k: string]: any };

                public toJSON(): { [k: string]: any };

                public static getTypeUrl(typeUrlPrefix?: string): string;
            }

            interface IBamlTyTuple {

                items?: (baml_bridge.cffi.v1.IBamlTy[]|null);
            }

            class BamlTyTuple implements IBamlTyTuple {

                constructor(properties?: baml_bridge.cffi.v1.IBamlTyTuple);

                public items: baml_bridge.cffi.v1.IBamlTy[];

                public static create(properties?: baml_bridge.cffi.v1.IBamlTyTuple): baml_bridge.cffi.v1.BamlTyTuple;

                public static encode(message: baml_bridge.cffi.v1.IBamlTyTuple, writer?: $protobuf.Writer): $protobuf.Writer;

                public static encodeDelimited(message: baml_bridge.cffi.v1.IBamlTyTuple, writer?: $protobuf.Writer): $protobuf.Writer;

                public static decode(reader: ($protobuf.Reader|Uint8Array), length?: number): baml_bridge.cffi.v1.BamlTyTuple;

                public static decodeDelimited(reader: ($protobuf.Reader|Uint8Array)): baml_bridge.cffi.v1.BamlTyTuple;

                public static verify(message: { [k: string]: any }): (string|null);

                public static fromObject(object: { [k: string]: any }): baml_bridge.cffi.v1.BamlTyTuple;

                public static toObject(message: baml_bridge.cffi.v1.BamlTyTuple, options?: $protobuf.IConversionOptions): { [k: string]: any };

                public toJSON(): { [k: string]: any };

                public static getTypeUrl(typeUrlPrefix?: string): string;
            }

            interface IBamlTyUnknown {
            }

            class BamlTyUnknown implements IBamlTyUnknown {

                constructor(properties?: baml_bridge.cffi.v1.IBamlTyUnknown);

                public static create(properties?: baml_bridge.cffi.v1.IBamlTyUnknown): baml_bridge.cffi.v1.BamlTyUnknown;

                public static encode(message: baml_bridge.cffi.v1.IBamlTyUnknown, writer?: $protobuf.Writer): $protobuf.Writer;

                public static encodeDelimited(message: baml_bridge.cffi.v1.IBamlTyUnknown, writer?: $protobuf.Writer): $protobuf.Writer;

                public static decode(reader: ($protobuf.Reader|Uint8Array), length?: number): baml_bridge.cffi.v1.BamlTyUnknown;

                public static decodeDelimited(reader: ($protobuf.Reader|Uint8Array)): baml_bridge.cffi.v1.BamlTyUnknown;

                public static verify(message: { [k: string]: any }): (string|null);

                public static fromObject(object: { [k: string]: any }): baml_bridge.cffi.v1.BamlTyUnknown;

                public static toObject(message: baml_bridge.cffi.v1.BamlTyUnknown, options?: $protobuf.IConversionOptions): { [k: string]: any };

                public toJSON(): { [k: string]: any };

                public static getTypeUrl(typeUrlPrefix?: string): string;
            }

            interface IBamlTyLiteral {

                stringValue?: (string|null);

                intValue?: (number|Long|null);

                boolValue?: (boolean|null);

                bigintValue?: (string|null);

                floatValue?: (string|null);
            }

            class BamlTyLiteral implements IBamlTyLiteral {

                constructor(properties?: baml_bridge.cffi.v1.IBamlTyLiteral);

                public stringValue?: (string|null);

                public intValue?: (number|Long|null);

                public boolValue?: (boolean|null);

                public bigintValue?: (string|null);

                public floatValue?: (string|null);

                public literal?: ("stringValue"|"intValue"|"boolValue"|"bigintValue"|"floatValue");

                public static create(properties?: baml_bridge.cffi.v1.IBamlTyLiteral): baml_bridge.cffi.v1.BamlTyLiteral;

                public static encode(message: baml_bridge.cffi.v1.IBamlTyLiteral, writer?: $protobuf.Writer): $protobuf.Writer;

                public static encodeDelimited(message: baml_bridge.cffi.v1.IBamlTyLiteral, writer?: $protobuf.Writer): $protobuf.Writer;

                public static decode(reader: ($protobuf.Reader|Uint8Array), length?: number): baml_bridge.cffi.v1.BamlTyLiteral;

                public static decodeDelimited(reader: ($protobuf.Reader|Uint8Array)): baml_bridge.cffi.v1.BamlTyLiteral;

                public static verify(message: { [k: string]: any }): (string|null);

                public static fromObject(object: { [k: string]: any }): baml_bridge.cffi.v1.BamlTyLiteral;

                public static toObject(message: baml_bridge.cffi.v1.BamlTyLiteral, options?: $protobuf.IConversionOptions): { [k: string]: any };

                public toJSON(): { [k: string]: any };

                public static getTypeUrl(typeUrlPrefix?: string): string;
            }

            enum BamlTyMediaKind {
                BAML_TY_MEDIA_KIND_UNSPECIFIED = 0,
                BAML_TY_MEDIA_KIND_IMAGE = 1,
                BAML_TY_MEDIA_KIND_AUDIO = 2,
                BAML_TY_MEDIA_KIND_VIDEO = 3,
                BAML_TY_MEDIA_KIND_PDF = 4,
                BAML_TY_MEDIA_KIND_GENERIC = 5
            }

            interface IBamlTyMedia {

                kind?: (baml_bridge.cffi.v1.BamlTyMediaKind|null);
            }

            class BamlTyMedia implements IBamlTyMedia {

                constructor(properties?: baml_bridge.cffi.v1.IBamlTyMedia);

                public kind: baml_bridge.cffi.v1.BamlTyMediaKind;

                public static create(properties?: baml_bridge.cffi.v1.IBamlTyMedia): baml_bridge.cffi.v1.BamlTyMedia;

                public static encode(message: baml_bridge.cffi.v1.IBamlTyMedia, writer?: $protobuf.Writer): $protobuf.Writer;

                public static encodeDelimited(message: baml_bridge.cffi.v1.IBamlTyMedia, writer?: $protobuf.Writer): $protobuf.Writer;

                public static decode(reader: ($protobuf.Reader|Uint8Array), length?: number): baml_bridge.cffi.v1.BamlTyMedia;

                public static decodeDelimited(reader: ($protobuf.Reader|Uint8Array)): baml_bridge.cffi.v1.BamlTyMedia;

                public static verify(message: { [k: string]: any }): (string|null);

                public static fromObject(object: { [k: string]: any }): baml_bridge.cffi.v1.BamlTyMedia;

                public static toObject(message: baml_bridge.cffi.v1.BamlTyMedia, options?: $protobuf.IConversionOptions): { [k: string]: any };

                public toJSON(): { [k: string]: any };

                public static getTypeUrl(typeUrlPrefix?: string): string;
            }

            interface IBamlTyInterface {

                name?: (string|null);

                live?: (number|Long|null);

                anonymousLabel?: (string|null);

                typeArgs?: (baml_bridge.cffi.v1.IBamlTy[]|null);

                bindings?: (baml_bridge.cffi.v1.IBamlTyAssociatedBinding[]|null);
            }

            class BamlTyInterface implements IBamlTyInterface {

                constructor(properties?: baml_bridge.cffi.v1.IBamlTyInterface);

                public name?: (string|null);

                public live?: (number|Long|null);

                public anonymousLabel?: (string|null);

                public typeArgs: baml_bridge.cffi.v1.IBamlTy[];

                public bindings: baml_bridge.cffi.v1.IBamlTyAssociatedBinding[];

                public head?: ("name"|"live"|"anonymousLabel");

                public static create(properties?: baml_bridge.cffi.v1.IBamlTyInterface): baml_bridge.cffi.v1.BamlTyInterface;

                public static encode(message: baml_bridge.cffi.v1.IBamlTyInterface, writer?: $protobuf.Writer): $protobuf.Writer;

                public static encodeDelimited(message: baml_bridge.cffi.v1.IBamlTyInterface, writer?: $protobuf.Writer): $protobuf.Writer;

                public static decode(reader: ($protobuf.Reader|Uint8Array), length?: number): baml_bridge.cffi.v1.BamlTyInterface;

                public static decodeDelimited(reader: ($protobuf.Reader|Uint8Array)): baml_bridge.cffi.v1.BamlTyInterface;

                public static verify(message: { [k: string]: any }): (string|null);

                public static fromObject(object: { [k: string]: any }): baml_bridge.cffi.v1.BamlTyInterface;

                public static toObject(message: baml_bridge.cffi.v1.BamlTyInterface, options?: $protobuf.IConversionOptions): { [k: string]: any };

                public toJSON(): { [k: string]: any };

                public static getTypeUrl(typeUrlPrefix?: string): string;
            }

            interface IBamlTyAssociatedBinding {

                name?: (string|null);

                ty?: (baml_bridge.cffi.v1.IBamlTy|null);
            }

            class BamlTyAssociatedBinding implements IBamlTyAssociatedBinding {

                constructor(properties?: baml_bridge.cffi.v1.IBamlTyAssociatedBinding);

                public name: string;

                public ty?: (baml_bridge.cffi.v1.IBamlTy|null);

                public static create(properties?: baml_bridge.cffi.v1.IBamlTyAssociatedBinding): baml_bridge.cffi.v1.BamlTyAssociatedBinding;

                public static encode(message: baml_bridge.cffi.v1.IBamlTyAssociatedBinding, writer?: $protobuf.Writer): $protobuf.Writer;

                public static encodeDelimited(message: baml_bridge.cffi.v1.IBamlTyAssociatedBinding, writer?: $protobuf.Writer): $protobuf.Writer;

                public static decode(reader: ($protobuf.Reader|Uint8Array), length?: number): baml_bridge.cffi.v1.BamlTyAssociatedBinding;

                public static decodeDelimited(reader: ($protobuf.Reader|Uint8Array)): baml_bridge.cffi.v1.BamlTyAssociatedBinding;

                public static verify(message: { [k: string]: any }): (string|null);

                public static fromObject(object: { [k: string]: any }): baml_bridge.cffi.v1.BamlTyAssociatedBinding;

                public static toObject(message: baml_bridge.cffi.v1.BamlTyAssociatedBinding, options?: $protobuf.IConversionOptions): { [k: string]: any };

                public toJSON(): { [k: string]: any };

                public static getTypeUrl(typeUrlPrefix?: string): string;
            }

            interface IBamlTyEnumVariant {

                name?: (string|null);

                live?: (number|Long|null);

                anonymousLabel?: (string|null);

                variant?: (string|null);
            }

            class BamlTyEnumVariant implements IBamlTyEnumVariant {

                constructor(properties?: baml_bridge.cffi.v1.IBamlTyEnumVariant);

                public name?: (string|null);

                public live?: (number|Long|null);

                public anonymousLabel?: (string|null);

                public variant: string;

                public head?: ("name"|"live"|"anonymousLabel");

                public static create(properties?: baml_bridge.cffi.v1.IBamlTyEnumVariant): baml_bridge.cffi.v1.BamlTyEnumVariant;

                public static encode(message: baml_bridge.cffi.v1.IBamlTyEnumVariant, writer?: $protobuf.Writer): $protobuf.Writer;

                public static encodeDelimited(message: baml_bridge.cffi.v1.IBamlTyEnumVariant, writer?: $protobuf.Writer): $protobuf.Writer;

                public static decode(reader: ($protobuf.Reader|Uint8Array), length?: number): baml_bridge.cffi.v1.BamlTyEnumVariant;

                public static decodeDelimited(reader: ($protobuf.Reader|Uint8Array)): baml_bridge.cffi.v1.BamlTyEnumVariant;

                public static verify(message: { [k: string]: any }): (string|null);

                public static fromObject(object: { [k: string]: any }): baml_bridge.cffi.v1.BamlTyEnumVariant;

                public static toObject(message: baml_bridge.cffi.v1.BamlTyEnumVariant, options?: $protobuf.IConversionOptions): { [k: string]: any };

                public toJSON(): { [k: string]: any };

                public static getTypeUrl(typeUrlPrefix?: string): string;
            }

            enum BamlTyFunctionParamMode {
                BAML_TY_FUNCTION_PARAM_MODE_UNSPECIFIED = 0,
                BAML_TY_FUNCTION_PARAM_MODE_REQUIRED = 1,
                BAML_TY_FUNCTION_PARAM_MODE_OPTIONAL = 2
            }

            interface IBamlTyFunctionParam {

                name?: (string|null);

                ty?: (baml_bridge.cffi.v1.IBamlTy|null);

                mode?: (baml_bridge.cffi.v1.BamlTyFunctionParamMode|null);
            }

            class BamlTyFunctionParam implements IBamlTyFunctionParam {

                constructor(properties?: baml_bridge.cffi.v1.IBamlTyFunctionParam);

                public name?: (string|null);

                public ty?: (baml_bridge.cffi.v1.IBamlTy|null);

                public mode: baml_bridge.cffi.v1.BamlTyFunctionParamMode;

                public static create(properties?: baml_bridge.cffi.v1.IBamlTyFunctionParam): baml_bridge.cffi.v1.BamlTyFunctionParam;

                public static encode(message: baml_bridge.cffi.v1.IBamlTyFunctionParam, writer?: $protobuf.Writer): $protobuf.Writer;

                public static encodeDelimited(message: baml_bridge.cffi.v1.IBamlTyFunctionParam, writer?: $protobuf.Writer): $protobuf.Writer;

                public static decode(reader: ($protobuf.Reader|Uint8Array), length?: number): baml_bridge.cffi.v1.BamlTyFunctionParam;

                public static decodeDelimited(reader: ($protobuf.Reader|Uint8Array)): baml_bridge.cffi.v1.BamlTyFunctionParam;

                public static verify(message: { [k: string]: any }): (string|null);

                public static fromObject(object: { [k: string]: any }): baml_bridge.cffi.v1.BamlTyFunctionParam;

                public static toObject(message: baml_bridge.cffi.v1.BamlTyFunctionParam, options?: $protobuf.IConversionOptions): { [k: string]: any };

                public toJSON(): { [k: string]: any };

                public static getTypeUrl(typeUrlPrefix?: string): string;
            }

            interface IBamlTyFunction {

                genericParams?: (string[]|null);

                params?: (baml_bridge.cffi.v1.IBamlTyFunctionParam[]|null);

                ret?: (baml_bridge.cffi.v1.IBamlTy|null);

                throws?: (baml_bridge.cffi.v1.IBamlTy|null);
            }

            class BamlTyFunction implements IBamlTyFunction {

                constructor(properties?: baml_bridge.cffi.v1.IBamlTyFunction);

                public genericParams: string[];

                public params: baml_bridge.cffi.v1.IBamlTyFunctionParam[];

                public ret?: (baml_bridge.cffi.v1.IBamlTy|null);

                public throws?: (baml_bridge.cffi.v1.IBamlTy|null);

                public static create(properties?: baml_bridge.cffi.v1.IBamlTyFunction): baml_bridge.cffi.v1.BamlTyFunction;

                public static encode(message: baml_bridge.cffi.v1.IBamlTyFunction, writer?: $protobuf.Writer): $protobuf.Writer;

                public static encodeDelimited(message: baml_bridge.cffi.v1.IBamlTyFunction, writer?: $protobuf.Writer): $protobuf.Writer;

                public static decode(reader: ($protobuf.Reader|Uint8Array), length?: number): baml_bridge.cffi.v1.BamlTyFunction;

                public static decodeDelimited(reader: ($protobuf.Reader|Uint8Array)): baml_bridge.cffi.v1.BamlTyFunction;

                public static verify(message: { [k: string]: any }): (string|null);

                public static fromObject(object: { [k: string]: any }): baml_bridge.cffi.v1.BamlTyFunction;

                public static toObject(message: baml_bridge.cffi.v1.BamlTyFunction, options?: $protobuf.IConversionOptions): { [k: string]: any };

                public toJSON(): { [k: string]: any };

                public static getTypeUrl(typeUrlPrefix?: string): string;
            }

            interface IBamlTyFuture {

                value?: (baml_bridge.cffi.v1.IBamlTy|null);

                error?: (baml_bridge.cffi.v1.IBamlTy|null);
            }

            class BamlTyFuture implements IBamlTyFuture {

                constructor(properties?: baml_bridge.cffi.v1.IBamlTyFuture);

                public value?: (baml_bridge.cffi.v1.IBamlTy|null);

                public error?: (baml_bridge.cffi.v1.IBamlTy|null);

                public static create(properties?: baml_bridge.cffi.v1.IBamlTyFuture): baml_bridge.cffi.v1.BamlTyFuture;

                public static encode(message: baml_bridge.cffi.v1.IBamlTyFuture, writer?: $protobuf.Writer): $protobuf.Writer;

                public static encodeDelimited(message: baml_bridge.cffi.v1.IBamlTyFuture, writer?: $protobuf.Writer): $protobuf.Writer;

                public static decode(reader: ($protobuf.Reader|Uint8Array), length?: number): baml_bridge.cffi.v1.BamlTyFuture;

                public static decodeDelimited(reader: ($protobuf.Reader|Uint8Array)): baml_bridge.cffi.v1.BamlTyFuture;

                public static verify(message: { [k: string]: any }): (string|null);

                public static fromObject(object: { [k: string]: any }): baml_bridge.cffi.v1.BamlTyFuture;

                public static toObject(message: baml_bridge.cffi.v1.BamlTyFuture, options?: $protobuf.IConversionOptions): { [k: string]: any };

                public toJSON(): { [k: string]: any };

                public static getTypeUrl(typeUrlPrefix?: string): string;
            }

            interface IBamlTyMetaType {
            }

            class BamlTyMetaType implements IBamlTyMetaType {

                constructor(properties?: baml_bridge.cffi.v1.IBamlTyMetaType);

                public static create(properties?: baml_bridge.cffi.v1.IBamlTyMetaType): baml_bridge.cffi.v1.BamlTyMetaType;

                public static encode(message: baml_bridge.cffi.v1.IBamlTyMetaType, writer?: $protobuf.Writer): $protobuf.Writer;

                public static encodeDelimited(message: baml_bridge.cffi.v1.IBamlTyMetaType, writer?: $protobuf.Writer): $protobuf.Writer;

                public static decode(reader: ($protobuf.Reader|Uint8Array), length?: number): baml_bridge.cffi.v1.BamlTyMetaType;

                public static decodeDelimited(reader: ($protobuf.Reader|Uint8Array)): baml_bridge.cffi.v1.BamlTyMetaType;

                public static verify(message: { [k: string]: any }): (string|null);

                public static fromObject(object: { [k: string]: any }): baml_bridge.cffi.v1.BamlTyMetaType;

                public static toObject(message: baml_bridge.cffi.v1.BamlTyMetaType, options?: $protobuf.IConversionOptions): { [k: string]: any };

                public toJSON(): { [k: string]: any };

                public static getTypeUrl(typeUrlPrefix?: string): string;
            }

            interface IBamlTyResource {
            }

            class BamlTyResource implements IBamlTyResource {

                constructor(properties?: baml_bridge.cffi.v1.IBamlTyResource);

                public static create(properties?: baml_bridge.cffi.v1.IBamlTyResource): baml_bridge.cffi.v1.BamlTyResource;

                public static encode(message: baml_bridge.cffi.v1.IBamlTyResource, writer?: $protobuf.Writer): $protobuf.Writer;

                public static encodeDelimited(message: baml_bridge.cffi.v1.IBamlTyResource, writer?: $protobuf.Writer): $protobuf.Writer;

                public static decode(reader: ($protobuf.Reader|Uint8Array), length?: number): baml_bridge.cffi.v1.BamlTyResource;

                public static decodeDelimited(reader: ($protobuf.Reader|Uint8Array)): baml_bridge.cffi.v1.BamlTyResource;

                public static verify(message: { [k: string]: any }): (string|null);

                public static fromObject(object: { [k: string]: any }): baml_bridge.cffi.v1.BamlTyResource;

                public static toObject(message: baml_bridge.cffi.v1.BamlTyResource, options?: $protobuf.IConversionOptions): { [k: string]: any };

                public toJSON(): { [k: string]: any };

                public static getTypeUrl(typeUrlPrefix?: string): string;
            }

            interface IBamlTyPromptAst {
            }

            class BamlTyPromptAst implements IBamlTyPromptAst {

                constructor(properties?: baml_bridge.cffi.v1.IBamlTyPromptAst);

                public static create(properties?: baml_bridge.cffi.v1.IBamlTyPromptAst): baml_bridge.cffi.v1.BamlTyPromptAst;

                public static encode(message: baml_bridge.cffi.v1.IBamlTyPromptAst, writer?: $protobuf.Writer): $protobuf.Writer;

                public static encodeDelimited(message: baml_bridge.cffi.v1.IBamlTyPromptAst, writer?: $protobuf.Writer): $protobuf.Writer;

                public static decode(reader: ($protobuf.Reader|Uint8Array), length?: number): baml_bridge.cffi.v1.BamlTyPromptAst;

                public static decodeDelimited(reader: ($protobuf.Reader|Uint8Array)): baml_bridge.cffi.v1.BamlTyPromptAst;

                public static verify(message: { [k: string]: any }): (string|null);

                public static fromObject(object: { [k: string]: any }): baml_bridge.cffi.v1.BamlTyPromptAst;

                public static toObject(message: baml_bridge.cffi.v1.BamlTyPromptAst, options?: $protobuf.IConversionOptions): { [k: string]: any };

                public toJSON(): { [k: string]: any };

                public static getTypeUrl(typeUrlPrefix?: string): string;
            }

            interface IBamlTyTypeVar {

                name?: (string|null);

                index?: (number|null);
            }

            class BamlTyTypeVar implements IBamlTyTypeVar {

                constructor(properties?: baml_bridge.cffi.v1.IBamlTyTypeVar);

                public name: string;

                public index: number;

                public static create(properties?: baml_bridge.cffi.v1.IBamlTyTypeVar): baml_bridge.cffi.v1.BamlTyTypeVar;

                public static encode(message: baml_bridge.cffi.v1.IBamlTyTypeVar, writer?: $protobuf.Writer): $protobuf.Writer;

                public static encodeDelimited(message: baml_bridge.cffi.v1.IBamlTyTypeVar, writer?: $protobuf.Writer): $protobuf.Writer;

                public static decode(reader: ($protobuf.Reader|Uint8Array), length?: number): baml_bridge.cffi.v1.BamlTyTypeVar;

                public static decodeDelimited(reader: ($protobuf.Reader|Uint8Array)): baml_bridge.cffi.v1.BamlTyTypeVar;

                public static verify(message: { [k: string]: any }): (string|null);

                public static fromObject(object: { [k: string]: any }): baml_bridge.cffi.v1.BamlTyTypeVar;

                public static toObject(message: baml_bridge.cffi.v1.BamlTyTypeVar, options?: $protobuf.IConversionOptions): { [k: string]: any };

                public toJSON(): { [k: string]: any };

                public static getTypeUrl(typeUrlPrefix?: string): string;
            }

            interface IBamlTyAssociatedTypeProjection {

                base?: (baml_bridge.cffi.v1.IBamlTy|null);

                "interface"?: (baml_bridge.cffi.v1.IBamlTy|null);

                member?: (string|null);
            }

            class BamlTyAssociatedTypeProjection implements IBamlTyAssociatedTypeProjection {

                constructor(properties?: baml_bridge.cffi.v1.IBamlTyAssociatedTypeProjection);

                public base?: (baml_bridge.cffi.v1.IBamlTy|null);

                public interface?: (baml_bridge.cffi.v1.IBamlTy|null);

                public member: string;

                public static create(properties?: baml_bridge.cffi.v1.IBamlTyAssociatedTypeProjection): baml_bridge.cffi.v1.BamlTyAssociatedTypeProjection;

                public static encode(message: baml_bridge.cffi.v1.IBamlTyAssociatedTypeProjection, writer?: $protobuf.Writer): $protobuf.Writer;

                public static encodeDelimited(message: baml_bridge.cffi.v1.IBamlTyAssociatedTypeProjection, writer?: $protobuf.Writer): $protobuf.Writer;

                public static decode(reader: ($protobuf.Reader|Uint8Array), length?: number): baml_bridge.cffi.v1.BamlTyAssociatedTypeProjection;

                public static decodeDelimited(reader: ($protobuf.Reader|Uint8Array)): baml_bridge.cffi.v1.BamlTyAssociatedTypeProjection;

                public static verify(message: { [k: string]: any }): (string|null);

                public static fromObject(object: { [k: string]: any }): baml_bridge.cffi.v1.BamlTyAssociatedTypeProjection;

                public static toObject(message: baml_bridge.cffi.v1.BamlTyAssociatedTypeProjection, options?: $protobuf.IConversionOptions): { [k: string]: any };

                public toJSON(): { [k: string]: any };

                public static getTypeUrl(typeUrlPrefix?: string): string;
            }

            interface IBamlTyNever {
            }

            class BamlTyNever implements IBamlTyNever {

                constructor(properties?: baml_bridge.cffi.v1.IBamlTyNever);

                public static create(properties?: baml_bridge.cffi.v1.IBamlTyNever): baml_bridge.cffi.v1.BamlTyNever;

                public static encode(message: baml_bridge.cffi.v1.IBamlTyNever, writer?: $protobuf.Writer): $protobuf.Writer;

                public static encodeDelimited(message: baml_bridge.cffi.v1.IBamlTyNever, writer?: $protobuf.Writer): $protobuf.Writer;

                public static decode(reader: ($protobuf.Reader|Uint8Array), length?: number): baml_bridge.cffi.v1.BamlTyNever;

                public static decodeDelimited(reader: ($protobuf.Reader|Uint8Array)): baml_bridge.cffi.v1.BamlTyNever;

                public static verify(message: { [k: string]: any }): (string|null);

                public static fromObject(object: { [k: string]: any }): baml_bridge.cffi.v1.BamlTyNever;

                public static toObject(message: baml_bridge.cffi.v1.BamlTyNever, options?: $protobuf.IConversionOptions): { [k: string]: any };

                public toJSON(): { [k: string]: any };

                public static getTypeUrl(typeUrlPrefix?: string): string;
            }

            interface IBamlOutboundResult {

                ok?: (baml_bridge.cffi.v1.IBamlOutboundValue|null);

                error?: (baml_bridge.cffi.v1.IBamlOutboundError|null);

                panic?: (baml_bridge.cffi.v1.IBamlOutboundPanic|null);
            }

            class BamlOutboundResult implements IBamlOutboundResult {

                constructor(properties?: baml_bridge.cffi.v1.IBamlOutboundResult);

                public ok?: (baml_bridge.cffi.v1.IBamlOutboundValue|null);

                public error?: (baml_bridge.cffi.v1.IBamlOutboundError|null);

                public panic?: (baml_bridge.cffi.v1.IBamlOutboundPanic|null);

                public result?: ("ok"|"error"|"panic");

                public static create(properties?: baml_bridge.cffi.v1.IBamlOutboundResult): baml_bridge.cffi.v1.BamlOutboundResult;

                public static encode(message: baml_bridge.cffi.v1.IBamlOutboundResult, writer?: $protobuf.Writer): $protobuf.Writer;

                public static encodeDelimited(message: baml_bridge.cffi.v1.IBamlOutboundResult, writer?: $protobuf.Writer): $protobuf.Writer;

                public static decode(reader: ($protobuf.Reader|Uint8Array), length?: number): baml_bridge.cffi.v1.BamlOutboundResult;

                public static decodeDelimited(reader: ($protobuf.Reader|Uint8Array)): baml_bridge.cffi.v1.BamlOutboundResult;

                public static verify(message: { [k: string]: any }): (string|null);

                public static fromObject(object: { [k: string]: any }): baml_bridge.cffi.v1.BamlOutboundResult;

                public static toObject(message: baml_bridge.cffi.v1.BamlOutboundResult, options?: $protobuf.IConversionOptions): { [k: string]: any };

                public toJSON(): { [k: string]: any };

                public static getTypeUrl(typeUrlPrefix?: string): string;
            }

            interface IBamlOutboundError {

                value?: (baml_bridge.cffi.v1.IBamlOutboundValue|null);

                trace?: (string[]|null);
            }

            class BamlOutboundError implements IBamlOutboundError {

                constructor(properties?: baml_bridge.cffi.v1.IBamlOutboundError);

                public value?: (baml_bridge.cffi.v1.IBamlOutboundValue|null);

                public trace: string[];

                public static create(properties?: baml_bridge.cffi.v1.IBamlOutboundError): baml_bridge.cffi.v1.BamlOutboundError;

                public static encode(message: baml_bridge.cffi.v1.IBamlOutboundError, writer?: $protobuf.Writer): $protobuf.Writer;

                public static encodeDelimited(message: baml_bridge.cffi.v1.IBamlOutboundError, writer?: $protobuf.Writer): $protobuf.Writer;

                public static decode(reader: ($protobuf.Reader|Uint8Array), length?: number): baml_bridge.cffi.v1.BamlOutboundError;

                public static decodeDelimited(reader: ($protobuf.Reader|Uint8Array)): baml_bridge.cffi.v1.BamlOutboundError;

                public static verify(message: { [k: string]: any }): (string|null);

                public static fromObject(object: { [k: string]: any }): baml_bridge.cffi.v1.BamlOutboundError;

                public static toObject(message: baml_bridge.cffi.v1.BamlOutboundError, options?: $protobuf.IConversionOptions): { [k: string]: any };

                public toJSON(): { [k: string]: any };

                public static getTypeUrl(typeUrlPrefix?: string): string;
            }

            interface IBamlOutboundPanic {

                value?: (baml_bridge.cffi.v1.IBamlOutboundValue|null);

                trace?: (string[]|null);

                isExitPanic?: (boolean|null);

                exitCode?: (number|Long|null);
            }

            class BamlOutboundPanic implements IBamlOutboundPanic {

                constructor(properties?: baml_bridge.cffi.v1.IBamlOutboundPanic);

                public value?: (baml_bridge.cffi.v1.IBamlOutboundValue|null);

                public trace: string[];

                public isExitPanic: boolean;

                public exitCode: (number|Long);

                public static create(properties?: baml_bridge.cffi.v1.IBamlOutboundPanic): baml_bridge.cffi.v1.BamlOutboundPanic;

                public static encode(message: baml_bridge.cffi.v1.IBamlOutboundPanic, writer?: $protobuf.Writer): $protobuf.Writer;

                public static encodeDelimited(message: baml_bridge.cffi.v1.IBamlOutboundPanic, writer?: $protobuf.Writer): $protobuf.Writer;

                public static decode(reader: ($protobuf.Reader|Uint8Array), length?: number): baml_bridge.cffi.v1.BamlOutboundPanic;

                public static decodeDelimited(reader: ($protobuf.Reader|Uint8Array)): baml_bridge.cffi.v1.BamlOutboundPanic;

                public static verify(message: { [k: string]: any }): (string|null);

                public static fromObject(object: { [k: string]: any }): baml_bridge.cffi.v1.BamlOutboundPanic;

                public static toObject(message: baml_bridge.cffi.v1.BamlOutboundPanic, options?: $protobuf.IConversionOptions): { [k: string]: any };

                public toJSON(): { [k: string]: any };

                public static getTypeUrl(typeUrlPrefix?: string): string;
            }

            interface IBamlOutboundValue {

                nullValue?: (baml_bridge.cffi.v1.IBamlValueNull|null);

                stringValue?: (string|null);

                intValue?: (number|Long|null);

                floatValue?: (number|null);

                boolValue?: (boolean|null);

                classValue?: (baml_bridge.cffi.v1.IBamlValueClass|null);

                enumValue?: (baml_bridge.cffi.v1.IBamlValueEnum|null);

                literalValue?: (baml_bridge.cffi.v1.IBamlLiteralValue|null);

                listValue?: (baml_bridge.cffi.v1.IBamlValueList|null);

                mapValue?: (baml_bridge.cffi.v1.IBamlValueMap|null);

                unionVariantValue?: (baml_bridge.cffi.v1.IBamlValueUnionVariant|null);

                handleValue?: (baml_bridge.cffi.v1.IBamlOutboundHandle|null);

                mediaValue?: (baml_bridge.cffi.v1.IBamlValueMedia|null);

                promptAstValue?: (baml_bridge.cffi.v1.IBamlValuePromptAst|null);

                uint8arrayValue?: (Uint8Array|null);

                bigintValue?: (string|null);

                tyValue?: (baml_bridge.cffi.v1.IBamlTy|null);

                tupleValue?: (baml_bridge.cffi.v1.IBamlValueTuple|null);
            }

            class BamlOutboundValue implements IBamlOutboundValue {

                constructor(properties?: baml_bridge.cffi.v1.IBamlOutboundValue);

                public nullValue?: (baml_bridge.cffi.v1.IBamlValueNull|null);

                public stringValue?: (string|null);

                public intValue?: (number|Long|null);

                public floatValue?: (number|null);

                public boolValue?: (boolean|null);

                public classValue?: (baml_bridge.cffi.v1.IBamlValueClass|null);

                public enumValue?: (baml_bridge.cffi.v1.IBamlValueEnum|null);

                public literalValue?: (baml_bridge.cffi.v1.IBamlLiteralValue|null);

                public listValue?: (baml_bridge.cffi.v1.IBamlValueList|null);

                public mapValue?: (baml_bridge.cffi.v1.IBamlValueMap|null);

                public unionVariantValue?: (baml_bridge.cffi.v1.IBamlValueUnionVariant|null);

                public handleValue?: (baml_bridge.cffi.v1.IBamlOutboundHandle|null);

                public mediaValue?: (baml_bridge.cffi.v1.IBamlValueMedia|null);

                public promptAstValue?: (baml_bridge.cffi.v1.IBamlValuePromptAst|null);

                public uint8arrayValue?: (Uint8Array|null);

                public bigintValue?: (string|null);

                public tyValue?: (baml_bridge.cffi.v1.IBamlTy|null);

                public tupleValue?: (baml_bridge.cffi.v1.IBamlValueTuple|null);

                public value?: ("nullValue"|"stringValue"|"intValue"|"floatValue"|"boolValue"|"classValue"|"enumValue"|"literalValue"|"listValue"|"mapValue"|"unionVariantValue"|"handleValue"|"mediaValue"|"promptAstValue"|"uint8arrayValue"|"bigintValue"|"tyValue"|"tupleValue");

                public static create(properties?: baml_bridge.cffi.v1.IBamlOutboundValue): baml_bridge.cffi.v1.BamlOutboundValue;

                public static encode(message: baml_bridge.cffi.v1.IBamlOutboundValue, writer?: $protobuf.Writer): $protobuf.Writer;

                public static encodeDelimited(message: baml_bridge.cffi.v1.IBamlOutboundValue, writer?: $protobuf.Writer): $protobuf.Writer;

                public static decode(reader: ($protobuf.Reader|Uint8Array), length?: number): baml_bridge.cffi.v1.BamlOutboundValue;

                public static decodeDelimited(reader: ($protobuf.Reader|Uint8Array)): baml_bridge.cffi.v1.BamlOutboundValue;

                public static verify(message: { [k: string]: any }): (string|null);

                public static fromObject(object: { [k: string]: any }): baml_bridge.cffi.v1.BamlOutboundValue;

                public static toObject(message: baml_bridge.cffi.v1.BamlOutboundValue, options?: $protobuf.IConversionOptions): { [k: string]: any };

                public toJSON(): { [k: string]: any };

                public static getTypeUrl(typeUrlPrefix?: string): string;
            }

            interface IBamlOutboundHandle {

                key?: (number|Long|null);

                handleType?: (baml_bridge.cffi.v1.BamlHandleType|null);

                ty?: (baml_bridge.cffi.v1.IBamlTy|null);

                pin?: (number|Long|null);
            }

            class BamlOutboundHandle implements IBamlOutboundHandle {

                constructor(properties?: baml_bridge.cffi.v1.IBamlOutboundHandle);

                public key: (number|Long);

                public handleType: baml_bridge.cffi.v1.BamlHandleType;

                public ty?: (baml_bridge.cffi.v1.IBamlTy|null);

                public pin: (number|Long);

                public static create(properties?: baml_bridge.cffi.v1.IBamlOutboundHandle): baml_bridge.cffi.v1.BamlOutboundHandle;

                public static encode(message: baml_bridge.cffi.v1.IBamlOutboundHandle, writer?: $protobuf.Writer): $protobuf.Writer;

                public static encodeDelimited(message: baml_bridge.cffi.v1.IBamlOutboundHandle, writer?: $protobuf.Writer): $protobuf.Writer;

                public static decode(reader: ($protobuf.Reader|Uint8Array), length?: number): baml_bridge.cffi.v1.BamlOutboundHandle;

                public static decodeDelimited(reader: ($protobuf.Reader|Uint8Array)): baml_bridge.cffi.v1.BamlOutboundHandle;

                public static verify(message: { [k: string]: any }): (string|null);

                public static fromObject(object: { [k: string]: any }): baml_bridge.cffi.v1.BamlOutboundHandle;

                public static toObject(message: baml_bridge.cffi.v1.BamlOutboundHandle, options?: $protobuf.IConversionOptions): { [k: string]: any };

                public toJSON(): { [k: string]: any };

                public static getTypeUrl(typeUrlPrefix?: string): string;
            }

            interface IBamlValueNull {
            }

            class BamlValueNull implements IBamlValueNull {

                constructor(properties?: baml_bridge.cffi.v1.IBamlValueNull);

                public static create(properties?: baml_bridge.cffi.v1.IBamlValueNull): baml_bridge.cffi.v1.BamlValueNull;

                public static encode(message: baml_bridge.cffi.v1.IBamlValueNull, writer?: $protobuf.Writer): $protobuf.Writer;

                public static encodeDelimited(message: baml_bridge.cffi.v1.IBamlValueNull, writer?: $protobuf.Writer): $protobuf.Writer;

                public static decode(reader: ($protobuf.Reader|Uint8Array), length?: number): baml_bridge.cffi.v1.BamlValueNull;

                public static decodeDelimited(reader: ($protobuf.Reader|Uint8Array)): baml_bridge.cffi.v1.BamlValueNull;

                public static verify(message: { [k: string]: any }): (string|null);

                public static fromObject(object: { [k: string]: any }): baml_bridge.cffi.v1.BamlValueNull;

                public static toObject(message: baml_bridge.cffi.v1.BamlValueNull, options?: $protobuf.IConversionOptions): { [k: string]: any };

                public toJSON(): { [k: string]: any };

                public static getTypeUrl(typeUrlPrefix?: string): string;
            }

            interface IBamlValueList {

                itemType?: (baml_bridge.cffi.v1.IBamlTy|null);

                items?: (baml_bridge.cffi.v1.IBamlOutboundValue[]|null);
            }

            class BamlValueList implements IBamlValueList {

                constructor(properties?: baml_bridge.cffi.v1.IBamlValueList);

                public itemType?: (baml_bridge.cffi.v1.IBamlTy|null);

                public items: baml_bridge.cffi.v1.IBamlOutboundValue[];

                public static create(properties?: baml_bridge.cffi.v1.IBamlValueList): baml_bridge.cffi.v1.BamlValueList;

                public static encode(message: baml_bridge.cffi.v1.IBamlValueList, writer?: $protobuf.Writer): $protobuf.Writer;

                public static encodeDelimited(message: baml_bridge.cffi.v1.IBamlValueList, writer?: $protobuf.Writer): $protobuf.Writer;

                public static decode(reader: ($protobuf.Reader|Uint8Array), length?: number): baml_bridge.cffi.v1.BamlValueList;

                public static decodeDelimited(reader: ($protobuf.Reader|Uint8Array)): baml_bridge.cffi.v1.BamlValueList;

                public static verify(message: { [k: string]: any }): (string|null);

                public static fromObject(object: { [k: string]: any }): baml_bridge.cffi.v1.BamlValueList;

                public static toObject(message: baml_bridge.cffi.v1.BamlValueList, options?: $protobuf.IConversionOptions): { [k: string]: any };

                public toJSON(): { [k: string]: any };

                public static getTypeUrl(typeUrlPrefix?: string): string;
            }

            interface IBamlValueTuple {

                items?: (baml_bridge.cffi.v1.IBamlOutboundValue[]|null);

                tupleType?: (baml_bridge.cffi.v1.IBamlTy|null);
            }

            class BamlValueTuple implements IBamlValueTuple {

                constructor(properties?: baml_bridge.cffi.v1.IBamlValueTuple);

                public items: baml_bridge.cffi.v1.IBamlOutboundValue[];

                public tupleType?: (baml_bridge.cffi.v1.IBamlTy|null);

                public static create(properties?: baml_bridge.cffi.v1.IBamlValueTuple): baml_bridge.cffi.v1.BamlValueTuple;

                public static encode(message: baml_bridge.cffi.v1.IBamlValueTuple, writer?: $protobuf.Writer): $protobuf.Writer;

                public static encodeDelimited(message: baml_bridge.cffi.v1.IBamlValueTuple, writer?: $protobuf.Writer): $protobuf.Writer;

                public static decode(reader: ($protobuf.Reader|Uint8Array), length?: number): baml_bridge.cffi.v1.BamlValueTuple;

                public static decodeDelimited(reader: ($protobuf.Reader|Uint8Array)): baml_bridge.cffi.v1.BamlValueTuple;

                public static verify(message: { [k: string]: any }): (string|null);

                public static fromObject(object: { [k: string]: any }): baml_bridge.cffi.v1.BamlValueTuple;

                public static toObject(message: baml_bridge.cffi.v1.BamlValueTuple, options?: $protobuf.IConversionOptions): { [k: string]: any };

                public toJSON(): { [k: string]: any };

                public static getTypeUrl(typeUrlPrefix?: string): string;
            }

            interface IBamlOutboundMapEntry {

                key?: (string|null);

                value?: (baml_bridge.cffi.v1.IBamlOutboundValue|null);
            }

            class BamlOutboundMapEntry implements IBamlOutboundMapEntry {

                constructor(properties?: baml_bridge.cffi.v1.IBamlOutboundMapEntry);

                public key: string;

                public value?: (baml_bridge.cffi.v1.IBamlOutboundValue|null);

                public static create(properties?: baml_bridge.cffi.v1.IBamlOutboundMapEntry): baml_bridge.cffi.v1.BamlOutboundMapEntry;

                public static encode(message: baml_bridge.cffi.v1.IBamlOutboundMapEntry, writer?: $protobuf.Writer): $protobuf.Writer;

                public static encodeDelimited(message: baml_bridge.cffi.v1.IBamlOutboundMapEntry, writer?: $protobuf.Writer): $protobuf.Writer;

                public static decode(reader: ($protobuf.Reader|Uint8Array), length?: number): baml_bridge.cffi.v1.BamlOutboundMapEntry;

                public static decodeDelimited(reader: ($protobuf.Reader|Uint8Array)): baml_bridge.cffi.v1.BamlOutboundMapEntry;

                public static verify(message: { [k: string]: any }): (string|null);

                public static fromObject(object: { [k: string]: any }): baml_bridge.cffi.v1.BamlOutboundMapEntry;

                public static toObject(message: baml_bridge.cffi.v1.BamlOutboundMapEntry, options?: $protobuf.IConversionOptions): { [k: string]: any };

                public toJSON(): { [k: string]: any };

                public static getTypeUrl(typeUrlPrefix?: string): string;
            }

            interface IBamlValueMap {

                keyType?: (baml_bridge.cffi.v1.IBamlTy|null);

                valueType?: (baml_bridge.cffi.v1.IBamlTy|null);

                entries?: (baml_bridge.cffi.v1.IBamlOutboundMapEntry[]|null);
            }

            class BamlValueMap implements IBamlValueMap {

                constructor(properties?: baml_bridge.cffi.v1.IBamlValueMap);

                public keyType?: (baml_bridge.cffi.v1.IBamlTy|null);

                public valueType?: (baml_bridge.cffi.v1.IBamlTy|null);

                public entries: baml_bridge.cffi.v1.IBamlOutboundMapEntry[];

                public static create(properties?: baml_bridge.cffi.v1.IBamlValueMap): baml_bridge.cffi.v1.BamlValueMap;

                public static encode(message: baml_bridge.cffi.v1.IBamlValueMap, writer?: $protobuf.Writer): $protobuf.Writer;

                public static encodeDelimited(message: baml_bridge.cffi.v1.IBamlValueMap, writer?: $protobuf.Writer): $protobuf.Writer;

                public static decode(reader: ($protobuf.Reader|Uint8Array), length?: number): baml_bridge.cffi.v1.BamlValueMap;

                public static decodeDelimited(reader: ($protobuf.Reader|Uint8Array)): baml_bridge.cffi.v1.BamlValueMap;

                public static verify(message: { [k: string]: any }): (string|null);

                public static fromObject(object: { [k: string]: any }): baml_bridge.cffi.v1.BamlValueMap;

                public static toObject(message: baml_bridge.cffi.v1.BamlValueMap, options?: $protobuf.IConversionOptions): { [k: string]: any };

                public toJSON(): { [k: string]: any };

                public static getTypeUrl(typeUrlPrefix?: string): string;
            }

            interface IBamlValueClass {

                name?: (string|null);

                fields?: (baml_bridge.cffi.v1.IBamlOutboundMapEntry[]|null);

                typeArgs?: (baml_bridge.cffi.v1.IBamlTy[]|null);
            }

            class BamlValueClass implements IBamlValueClass {

                constructor(properties?: baml_bridge.cffi.v1.IBamlValueClass);

                public name: string;

                public fields: baml_bridge.cffi.v1.IBamlOutboundMapEntry[];

                public typeArgs: baml_bridge.cffi.v1.IBamlTy[];

                public static create(properties?: baml_bridge.cffi.v1.IBamlValueClass): baml_bridge.cffi.v1.BamlValueClass;

                public static encode(message: baml_bridge.cffi.v1.IBamlValueClass, writer?: $protobuf.Writer): $protobuf.Writer;

                public static encodeDelimited(message: baml_bridge.cffi.v1.IBamlValueClass, writer?: $protobuf.Writer): $protobuf.Writer;

                public static decode(reader: ($protobuf.Reader|Uint8Array), length?: number): baml_bridge.cffi.v1.BamlValueClass;

                public static decodeDelimited(reader: ($protobuf.Reader|Uint8Array)): baml_bridge.cffi.v1.BamlValueClass;

                public static verify(message: { [k: string]: any }): (string|null);

                public static fromObject(object: { [k: string]: any }): baml_bridge.cffi.v1.BamlValueClass;

                public static toObject(message: baml_bridge.cffi.v1.BamlValueClass, options?: $protobuf.IConversionOptions): { [k: string]: any };

                public toJSON(): { [k: string]: any };

                public static getTypeUrl(typeUrlPrefix?: string): string;
            }

            interface IBamlValueEnum {

                name?: (string|null);

                value?: (string|null);

                isDynamic?: (boolean|null);
            }

            class BamlValueEnum implements IBamlValueEnum {

                constructor(properties?: baml_bridge.cffi.v1.IBamlValueEnum);

                public name: string;

                public value: string;

                public isDynamic: boolean;

                public static create(properties?: baml_bridge.cffi.v1.IBamlValueEnum): baml_bridge.cffi.v1.BamlValueEnum;

                public static encode(message: baml_bridge.cffi.v1.IBamlValueEnum, writer?: $protobuf.Writer): $protobuf.Writer;

                public static encodeDelimited(message: baml_bridge.cffi.v1.IBamlValueEnum, writer?: $protobuf.Writer): $protobuf.Writer;

                public static decode(reader: ($protobuf.Reader|Uint8Array), length?: number): baml_bridge.cffi.v1.BamlValueEnum;

                public static decodeDelimited(reader: ($protobuf.Reader|Uint8Array)): baml_bridge.cffi.v1.BamlValueEnum;

                public static verify(message: { [k: string]: any }): (string|null);

                public static fromObject(object: { [k: string]: any }): baml_bridge.cffi.v1.BamlValueEnum;

                public static toObject(message: baml_bridge.cffi.v1.BamlValueEnum, options?: $protobuf.IConversionOptions): { [k: string]: any };

                public toJSON(): { [k: string]: any };

                public static getTypeUrl(typeUrlPrefix?: string): string;
            }

            interface IBamlValueUnionVariant {

                name?: (string|null);

                isOptional?: (boolean|null);

                isSinglePattern?: (boolean|null);

                selfType?: (baml_bridge.cffi.v1.IBamlTy|null);

                valueOptionName?: (string|null);

                value?: (baml_bridge.cffi.v1.IBamlOutboundValue|null);

                selectedOptionIndex?: (number|null);
            }

            class BamlValueUnionVariant implements IBamlValueUnionVariant {

                constructor(properties?: baml_bridge.cffi.v1.IBamlValueUnionVariant);

                public name: string;

                public isOptional: boolean;

                public isSinglePattern: boolean;

                public selfType?: (baml_bridge.cffi.v1.IBamlTy|null);

                public valueOptionName: string;

                public value?: (baml_bridge.cffi.v1.IBamlOutboundValue|null);

                public selectedOptionIndex?: (number|null);

                public static create(properties?: baml_bridge.cffi.v1.IBamlValueUnionVariant): baml_bridge.cffi.v1.BamlValueUnionVariant;

                public static encode(message: baml_bridge.cffi.v1.IBamlValueUnionVariant, writer?: $protobuf.Writer): $protobuf.Writer;

                public static encodeDelimited(message: baml_bridge.cffi.v1.IBamlValueUnionVariant, writer?: $protobuf.Writer): $protobuf.Writer;

                public static decode(reader: ($protobuf.Reader|Uint8Array), length?: number): baml_bridge.cffi.v1.BamlValueUnionVariant;

                public static decodeDelimited(reader: ($protobuf.Reader|Uint8Array)): baml_bridge.cffi.v1.BamlValueUnionVariant;

                public static verify(message: { [k: string]: any }): (string|null);

                public static fromObject(object: { [k: string]: any }): baml_bridge.cffi.v1.BamlValueUnionVariant;

                public static toObject(message: baml_bridge.cffi.v1.BamlValueUnionVariant, options?: $protobuf.IConversionOptions): { [k: string]: any };

                public toJSON(): { [k: string]: any };

                public static getTypeUrl(typeUrlPrefix?: string): string;
            }

            enum MediaTypeEnum {
                MEDIA_TYPE_UNSPECIFIED = 0,
                IMAGE = 1,
                AUDIO = 2,
                PDF = 3,
                VIDEO = 4
            }

            interface IBamlValueMedia {

                media?: (baml_bridge.cffi.v1.MediaTypeEnum|null);

                mimeType?: (string|null);

                url?: (string|null);

                base64?: (string|null);

                fileContent?: (baml_bridge.cffi.v1.IBamlValueMediaFileContent|null);
            }

            class BamlValueMedia implements IBamlValueMedia {

                constructor(properties?: baml_bridge.cffi.v1.IBamlValueMedia);

                public media: baml_bridge.cffi.v1.MediaTypeEnum;

                public mimeType?: (string|null);

                public url?: (string|null);

                public base64?: (string|null);

                public fileContent?: (baml_bridge.cffi.v1.IBamlValueMediaFileContent|null);

                public value?: ("url"|"base64"|"fileContent");

                public static create(properties?: baml_bridge.cffi.v1.IBamlValueMedia): baml_bridge.cffi.v1.BamlValueMedia;

                public static encode(message: baml_bridge.cffi.v1.IBamlValueMedia, writer?: $protobuf.Writer): $protobuf.Writer;

                public static encodeDelimited(message: baml_bridge.cffi.v1.IBamlValueMedia, writer?: $protobuf.Writer): $protobuf.Writer;

                public static decode(reader: ($protobuf.Reader|Uint8Array), length?: number): baml_bridge.cffi.v1.BamlValueMedia;

                public static decodeDelimited(reader: ($protobuf.Reader|Uint8Array)): baml_bridge.cffi.v1.BamlValueMedia;

                public static verify(message: { [k: string]: any }): (string|null);

                public static fromObject(object: { [k: string]: any }): baml_bridge.cffi.v1.BamlValueMedia;

                public static toObject(message: baml_bridge.cffi.v1.BamlValueMedia, options?: $protobuf.IConversionOptions): { [k: string]: any };

                public toJSON(): { [k: string]: any };

                public static getTypeUrl(typeUrlPrefix?: string): string;
            }

            interface IBamlValueMediaFileContent {

                name?: (string|null);

                base64?: (string|null);
            }

            class BamlValueMediaFileContent implements IBamlValueMediaFileContent {

                constructor(properties?: baml_bridge.cffi.v1.IBamlValueMediaFileContent);

                public name: string;

                public base64: string;

                public static create(properties?: baml_bridge.cffi.v1.IBamlValueMediaFileContent): baml_bridge.cffi.v1.BamlValueMediaFileContent;

                public static encode(message: baml_bridge.cffi.v1.IBamlValueMediaFileContent, writer?: $protobuf.Writer): $protobuf.Writer;

                public static encodeDelimited(message: baml_bridge.cffi.v1.IBamlValueMediaFileContent, writer?: $protobuf.Writer): $protobuf.Writer;

                public static decode(reader: ($protobuf.Reader|Uint8Array), length?: number): baml_bridge.cffi.v1.BamlValueMediaFileContent;

                public static decodeDelimited(reader: ($protobuf.Reader|Uint8Array)): baml_bridge.cffi.v1.BamlValueMediaFileContent;

                public static verify(message: { [k: string]: any }): (string|null);

                public static fromObject(object: { [k: string]: any }): baml_bridge.cffi.v1.BamlValueMediaFileContent;

                public static toObject(message: baml_bridge.cffi.v1.BamlValueMediaFileContent, options?: $protobuf.IConversionOptions): { [k: string]: any };

                public toJSON(): { [k: string]: any };

                public static getTypeUrl(typeUrlPrefix?: string): string;
            }

            interface IBamlValuePromptAst {

                simple?: (baml_bridge.cffi.v1.IBamlValuePromptAstSimple|null);

                message?: (baml_bridge.cffi.v1.IBamlValuePromptAstMessage|null);

                multiple?: (baml_bridge.cffi.v1.IBamlValuePromptAstMultiple|null);
            }

            class BamlValuePromptAst implements IBamlValuePromptAst {

                constructor(properties?: baml_bridge.cffi.v1.IBamlValuePromptAst);

                public simple?: (baml_bridge.cffi.v1.IBamlValuePromptAstSimple|null);

                public message?: (baml_bridge.cffi.v1.IBamlValuePromptAstMessage|null);

                public multiple?: (baml_bridge.cffi.v1.IBamlValuePromptAstMultiple|null);

                public value?: ("simple"|"message"|"multiple");

                public static create(properties?: baml_bridge.cffi.v1.IBamlValuePromptAst): baml_bridge.cffi.v1.BamlValuePromptAst;

                public static encode(message: baml_bridge.cffi.v1.IBamlValuePromptAst, writer?: $protobuf.Writer): $protobuf.Writer;

                public static encodeDelimited(message: baml_bridge.cffi.v1.IBamlValuePromptAst, writer?: $protobuf.Writer): $protobuf.Writer;

                public static decode(reader: ($protobuf.Reader|Uint8Array), length?: number): baml_bridge.cffi.v1.BamlValuePromptAst;

                public static decodeDelimited(reader: ($protobuf.Reader|Uint8Array)): baml_bridge.cffi.v1.BamlValuePromptAst;

                public static verify(message: { [k: string]: any }): (string|null);

                public static fromObject(object: { [k: string]: any }): baml_bridge.cffi.v1.BamlValuePromptAst;

                public static toObject(message: baml_bridge.cffi.v1.BamlValuePromptAst, options?: $protobuf.IConversionOptions): { [k: string]: any };

                public toJSON(): { [k: string]: any };

                public static getTypeUrl(typeUrlPrefix?: string): string;
            }

            interface IBamlValuePromptAstMessage {

                role?: (string|null);

                content?: (baml_bridge.cffi.v1.IBamlValuePromptAstSimple|null);

                metadataAsJson?: (string|null);
            }

            class BamlValuePromptAstMessage implements IBamlValuePromptAstMessage {

                constructor(properties?: baml_bridge.cffi.v1.IBamlValuePromptAstMessage);

                public role: string;

                public content?: (baml_bridge.cffi.v1.IBamlValuePromptAstSimple|null);

                public metadataAsJson: string;

                public static create(properties?: baml_bridge.cffi.v1.IBamlValuePromptAstMessage): baml_bridge.cffi.v1.BamlValuePromptAstMessage;

                public static encode(message: baml_bridge.cffi.v1.IBamlValuePromptAstMessage, writer?: $protobuf.Writer): $protobuf.Writer;

                public static encodeDelimited(message: baml_bridge.cffi.v1.IBamlValuePromptAstMessage, writer?: $protobuf.Writer): $protobuf.Writer;

                public static decode(reader: ($protobuf.Reader|Uint8Array), length?: number): baml_bridge.cffi.v1.BamlValuePromptAstMessage;

                public static decodeDelimited(reader: ($protobuf.Reader|Uint8Array)): baml_bridge.cffi.v1.BamlValuePromptAstMessage;

                public static verify(message: { [k: string]: any }): (string|null);

                public static fromObject(object: { [k: string]: any }): baml_bridge.cffi.v1.BamlValuePromptAstMessage;

                public static toObject(message: baml_bridge.cffi.v1.BamlValuePromptAstMessage, options?: $protobuf.IConversionOptions): { [k: string]: any };

                public toJSON(): { [k: string]: any };

                public static getTypeUrl(typeUrlPrefix?: string): string;
            }

            interface IBamlValuePromptAstMultiple {

                items?: (baml_bridge.cffi.v1.IBamlValuePromptAst[]|null);
            }

            class BamlValuePromptAstMultiple implements IBamlValuePromptAstMultiple {

                constructor(properties?: baml_bridge.cffi.v1.IBamlValuePromptAstMultiple);

                public items: baml_bridge.cffi.v1.IBamlValuePromptAst[];

                public static create(properties?: baml_bridge.cffi.v1.IBamlValuePromptAstMultiple): baml_bridge.cffi.v1.BamlValuePromptAstMultiple;

                public static encode(message: baml_bridge.cffi.v1.IBamlValuePromptAstMultiple, writer?: $protobuf.Writer): $protobuf.Writer;

                public static encodeDelimited(message: baml_bridge.cffi.v1.IBamlValuePromptAstMultiple, writer?: $protobuf.Writer): $protobuf.Writer;

                public static decode(reader: ($protobuf.Reader|Uint8Array), length?: number): baml_bridge.cffi.v1.BamlValuePromptAstMultiple;

                public static decodeDelimited(reader: ($protobuf.Reader|Uint8Array)): baml_bridge.cffi.v1.BamlValuePromptAstMultiple;

                public static verify(message: { [k: string]: any }): (string|null);

                public static fromObject(object: { [k: string]: any }): baml_bridge.cffi.v1.BamlValuePromptAstMultiple;

                public static toObject(message: baml_bridge.cffi.v1.BamlValuePromptAstMultiple, options?: $protobuf.IConversionOptions): { [k: string]: any };

                public toJSON(): { [k: string]: any };

                public static getTypeUrl(typeUrlPrefix?: string): string;
            }

            interface IBamlValuePromptAstSimple {

                string?: (string|null);

                media?: (baml_bridge.cffi.v1.IBamlValueMedia|null);

                multiple?: (baml_bridge.cffi.v1.IBamlValuePromptAstSimpleMultiple|null);
            }

            class BamlValuePromptAstSimple implements IBamlValuePromptAstSimple {

                constructor(properties?: baml_bridge.cffi.v1.IBamlValuePromptAstSimple);

                public string?: (string|null);

                public media?: (baml_bridge.cffi.v1.IBamlValueMedia|null);

                public multiple?: (baml_bridge.cffi.v1.IBamlValuePromptAstSimpleMultiple|null);

                public value?: ("string"|"media"|"multiple");

                public static create(properties?: baml_bridge.cffi.v1.IBamlValuePromptAstSimple): baml_bridge.cffi.v1.BamlValuePromptAstSimple;

                public static encode(message: baml_bridge.cffi.v1.IBamlValuePromptAstSimple, writer?: $protobuf.Writer): $protobuf.Writer;

                public static encodeDelimited(message: baml_bridge.cffi.v1.IBamlValuePromptAstSimple, writer?: $protobuf.Writer): $protobuf.Writer;

                public static decode(reader: ($protobuf.Reader|Uint8Array), length?: number): baml_bridge.cffi.v1.BamlValuePromptAstSimple;

                public static decodeDelimited(reader: ($protobuf.Reader|Uint8Array)): baml_bridge.cffi.v1.BamlValuePromptAstSimple;

                public static verify(message: { [k: string]: any }): (string|null);

                public static fromObject(object: { [k: string]: any }): baml_bridge.cffi.v1.BamlValuePromptAstSimple;

                public static toObject(message: baml_bridge.cffi.v1.BamlValuePromptAstSimple, options?: $protobuf.IConversionOptions): { [k: string]: any };

                public toJSON(): { [k: string]: any };

                public static getTypeUrl(typeUrlPrefix?: string): string;
            }

            interface IBamlValuePromptAstSimpleMultiple {

                items?: (baml_bridge.cffi.v1.IBamlValuePromptAstSimple[]|null);
            }

            class BamlValuePromptAstSimpleMultiple implements IBamlValuePromptAstSimpleMultiple {

                constructor(properties?: baml_bridge.cffi.v1.IBamlValuePromptAstSimpleMultiple);

                public items: baml_bridge.cffi.v1.IBamlValuePromptAstSimple[];

                public static create(properties?: baml_bridge.cffi.v1.IBamlValuePromptAstSimpleMultiple): baml_bridge.cffi.v1.BamlValuePromptAstSimpleMultiple;

                public static encode(message: baml_bridge.cffi.v1.IBamlValuePromptAstSimpleMultiple, writer?: $protobuf.Writer): $protobuf.Writer;

                public static encodeDelimited(message: baml_bridge.cffi.v1.IBamlValuePromptAstSimpleMultiple, writer?: $protobuf.Writer): $protobuf.Writer;

                public static decode(reader: ($protobuf.Reader|Uint8Array), length?: number): baml_bridge.cffi.v1.BamlValuePromptAstSimpleMultiple;

                public static decodeDelimited(reader: ($protobuf.Reader|Uint8Array)): baml_bridge.cffi.v1.BamlValuePromptAstSimpleMultiple;

                public static verify(message: { [k: string]: any }): (string|null);

                public static fromObject(object: { [k: string]: any }): baml_bridge.cffi.v1.BamlValuePromptAstSimpleMultiple;

                public static toObject(message: baml_bridge.cffi.v1.BamlValuePromptAstSimpleMultiple, options?: $protobuf.IConversionOptions): { [k: string]: any };

                public toJSON(): { [k: string]: any };

                public static getTypeUrl(typeUrlPrefix?: string): string;
            }

            interface IBamlToHostCall {

                args?: (baml_bridge.cffi.v1.IBamlToHostArg[]|null);
            }

            class BamlToHostCall implements IBamlToHostCall {

                constructor(properties?: baml_bridge.cffi.v1.IBamlToHostCall);

                public args: baml_bridge.cffi.v1.IBamlToHostArg[];

                public static create(properties?: baml_bridge.cffi.v1.IBamlToHostCall): baml_bridge.cffi.v1.BamlToHostCall;

                public static encode(message: baml_bridge.cffi.v1.IBamlToHostCall, writer?: $protobuf.Writer): $protobuf.Writer;

                public static encodeDelimited(message: baml_bridge.cffi.v1.IBamlToHostCall, writer?: $protobuf.Writer): $protobuf.Writer;

                public static decode(reader: ($protobuf.Reader|Uint8Array), length?: number): baml_bridge.cffi.v1.BamlToHostCall;

                public static decodeDelimited(reader: ($protobuf.Reader|Uint8Array)): baml_bridge.cffi.v1.BamlToHostCall;

                public static verify(message: { [k: string]: any }): (string|null);

                public static fromObject(object: { [k: string]: any }): baml_bridge.cffi.v1.BamlToHostCall;

                public static toObject(message: baml_bridge.cffi.v1.BamlToHostCall, options?: $protobuf.IConversionOptions): { [k: string]: any };

                public toJSON(): { [k: string]: any };

                public static getTypeUrl(typeUrlPrefix?: string): string;
            }

            interface IHostInvocation {

                hostValueKey?: (number|Long|null);

                callbackId?: (number|null);

                applicationArgs?: (Uint8Array|null);

                effectiveState?: (number|Long|null);

                hostEnvironment?: (number|Long|null);

                cancel?: (baml_bridge.cffi.v1.IBamlOutboundValue|null);

                deadlineNs?: (number|Long|null);
            }

            class HostInvocation implements IHostInvocation {

                constructor(properties?: baml_bridge.cffi.v1.IHostInvocation);

                public hostValueKey: (number|Long);

                public callbackId: number;

                public applicationArgs: Uint8Array;

                public effectiveState: (number|Long);

                public hostEnvironment: (number|Long);

                public cancel?: (baml_bridge.cffi.v1.IBamlOutboundValue|null);

                public deadlineNs?: (number|Long|null);

                public static create(properties?: baml_bridge.cffi.v1.IHostInvocation): baml_bridge.cffi.v1.HostInvocation;

                public static encode(message: baml_bridge.cffi.v1.IHostInvocation, writer?: $protobuf.Writer): $protobuf.Writer;

                public static encodeDelimited(message: baml_bridge.cffi.v1.IHostInvocation, writer?: $protobuf.Writer): $protobuf.Writer;

                public static decode(reader: ($protobuf.Reader|Uint8Array), length?: number): baml_bridge.cffi.v1.HostInvocation;

                public static decodeDelimited(reader: ($protobuf.Reader|Uint8Array)): baml_bridge.cffi.v1.HostInvocation;

                public static verify(message: { [k: string]: any }): (string|null);

                public static fromObject(object: { [k: string]: any }): baml_bridge.cffi.v1.HostInvocation;

                public static toObject(message: baml_bridge.cffi.v1.HostInvocation, options?: $protobuf.IConversionOptions): { [k: string]: any };

                public toJSON(): { [k: string]: any };

                public static getTypeUrl(typeUrlPrefix?: string): string;
            }

            interface IBamlToHostArg {

                value?: (baml_bridge.cffi.v1.IBamlOutboundValue|null);

                argName?: (string|null);

                isOptionalArg?: (boolean|null);
            }

            class BamlToHostArg implements IBamlToHostArg {

                constructor(properties?: baml_bridge.cffi.v1.IBamlToHostArg);

                public value?: (baml_bridge.cffi.v1.IBamlOutboundValue|null);

                public argName: string;

                public isOptionalArg: boolean;

                public static create(properties?: baml_bridge.cffi.v1.IBamlToHostArg): baml_bridge.cffi.v1.BamlToHostArg;

                public static encode(message: baml_bridge.cffi.v1.IBamlToHostArg, writer?: $protobuf.Writer): $protobuf.Writer;

                public static encodeDelimited(message: baml_bridge.cffi.v1.IBamlToHostArg, writer?: $protobuf.Writer): $protobuf.Writer;

                public static decode(reader: ($protobuf.Reader|Uint8Array), length?: number): baml_bridge.cffi.v1.BamlToHostArg;

                public static decodeDelimited(reader: ($protobuf.Reader|Uint8Array)): baml_bridge.cffi.v1.BamlToHostArg;

                public static verify(message: { [k: string]: any }): (string|null);

                public static fromObject(object: { [k: string]: any }): baml_bridge.cffi.v1.BamlToHostArg;

                public static toObject(message: baml_bridge.cffi.v1.BamlToHostArg, options?: $protobuf.IConversionOptions): { [k: string]: any };

                public toJSON(): { [k: string]: any };

                public static getTypeUrl(typeUrlPrefix?: string): string;
            }

            interface IBamlLiteralValue {

                stringValue?: (string|null);

                intValue?: (number|Long|null);

                boolValue?: (boolean|null);

                bigintValue?: (string|null);

                floatValue?: (string|null);
            }

            class BamlLiteralValue implements IBamlLiteralValue {

                constructor(properties?: baml_bridge.cffi.v1.IBamlLiteralValue);

                public stringValue?: (string|null);

                public intValue?: (number|Long|null);

                public boolValue?: (boolean|null);

                public bigintValue?: (string|null);

                public floatValue?: (string|null);

                public literal?: ("stringValue"|"intValue"|"boolValue"|"bigintValue"|"floatValue");

                public static create(properties?: baml_bridge.cffi.v1.IBamlLiteralValue): baml_bridge.cffi.v1.BamlLiteralValue;

                public static encode(message: baml_bridge.cffi.v1.IBamlLiteralValue, writer?: $protobuf.Writer): $protobuf.Writer;

                public static encodeDelimited(message: baml_bridge.cffi.v1.IBamlLiteralValue, writer?: $protobuf.Writer): $protobuf.Writer;

                public static decode(reader: ($protobuf.Reader|Uint8Array), length?: number): baml_bridge.cffi.v1.BamlLiteralValue;

                public static decodeDelimited(reader: ($protobuf.Reader|Uint8Array)): baml_bridge.cffi.v1.BamlLiteralValue;

                public static verify(message: { [k: string]: any }): (string|null);

                public static fromObject(object: { [k: string]: any }): baml_bridge.cffi.v1.BamlLiteralValue;

                public static toObject(message: baml_bridge.cffi.v1.BamlLiteralValue, options?: $protobuf.IConversionOptions): { [k: string]: any };

                public toJSON(): { [k: string]: any };

                public static getTypeUrl(typeUrlPrefix?: string): string;
            }
        }
    }
}
