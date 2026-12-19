/*eslint-disable block-scoped-var, id-length, no-control-regex, no-magic-numbers, no-prototype-builtins, no-redeclare, no-shadow, no-var, sort-vars*/
import $protobuf from "protobufjs/minimal.js";

const $Reader = $protobuf.Reader, $Writer = $protobuf.Writer, $util = $protobuf.util;

const $root = $protobuf.roots["default"] || ($protobuf.roots["default"] = {});

export const baml_bridge = $root.baml_bridge = (() => {

    const baml_bridge = {};

    baml_bridge.cffi = (function() {

        const cffi = {};

        cffi.v1 = (function() {

            const v1 = {};

            v1.InboundValue = (function() {

                function InboundValue(properties) {
                    if (properties)
                        for (let keys = Object.keys(properties), i = 0; i < keys.length; ++i)
                            if (properties[keys[i]] != null && keys[i] !== "__proto__")
                                this[keys[i]] = properties[keys[i]];
                }

                InboundValue.prototype.valueType = null;

                InboundValue.prototype.stringValue = null;

                InboundValue.prototype.intValue = null;

                InboundValue.prototype.floatValue = null;

                InboundValue.prototype.boolValue = null;

                InboundValue.prototype.listValue = null;

                InboundValue.prototype.mapValue = null;

                InboundValue.prototype.classValue = null;

                InboundValue.prototype.enumValue = null;

                InboundValue.prototype.handle = null;

                InboundValue.prototype.uint8arrayValue = null;

                InboundValue.prototype.bigintValue = null;

                InboundValue.prototype.tyValue = null;

                InboundValue.prototype.mediaValue = null;

                InboundValue.prototype.promptAstValue = null;

                InboundValue.prototype.jsNumberValue = null;

                let $oneOfFields;

                Object.defineProperty(InboundValue.prototype, "value", {
                    get: $util.oneOfGetter($oneOfFields = ["stringValue", "intValue", "floatValue", "boolValue", "listValue", "mapValue", "classValue", "enumValue", "handle", "uint8arrayValue", "bigintValue", "tyValue", "mediaValue", "promptAstValue", "jsNumberValue"]),
                    set: $util.oneOfSetter($oneOfFields)
                });

                InboundValue.create = function create(properties) {
                    return new InboundValue(properties);
                };

                InboundValue.encode = function encode(message, writer, q) {
                    if (!writer)
                        writer = $Writer.create();
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    if (message.valueType != null && Object.hasOwnProperty.call(message, "valueType"))
                        $root.baml_bridge.cffi.v1.BamlTy.encode(message.valueType, writer.uint32(10).fork(), q + 1).ldelim();
                    if (message.stringValue != null && Object.hasOwnProperty.call(message, "stringValue"))
                        writer.uint32(18).string(message.stringValue);
                    if (message.intValue != null && Object.hasOwnProperty.call(message, "intValue"))
                        writer.uint32(24).int64(message.intValue);
                    if (message.floatValue != null && Object.hasOwnProperty.call(message, "floatValue"))
                        writer.uint32(33).double(message.floatValue);
                    if (message.boolValue != null && Object.hasOwnProperty.call(message, "boolValue"))
                        writer.uint32(40).bool(message.boolValue);
                    if (message.listValue != null && Object.hasOwnProperty.call(message, "listValue"))
                        $root.baml_bridge.cffi.v1.InboundListValue.encode(message.listValue, writer.uint32(50).fork(), q + 1).ldelim();
                    if (message.mapValue != null && Object.hasOwnProperty.call(message, "mapValue"))
                        $root.baml_bridge.cffi.v1.InboundMapValue.encode(message.mapValue, writer.uint32(58).fork(), q + 1).ldelim();
                    if (message.classValue != null && Object.hasOwnProperty.call(message, "classValue"))
                        $root.baml_bridge.cffi.v1.InboundClassValue.encode(message.classValue, writer.uint32(66).fork(), q + 1).ldelim();
                    if (message.enumValue != null && Object.hasOwnProperty.call(message, "enumValue"))
                        $root.baml_bridge.cffi.v1.InboundEnumValue.encode(message.enumValue, writer.uint32(74).fork(), q + 1).ldelim();
                    if (message.handle != null && Object.hasOwnProperty.call(message, "handle"))
                        $root.baml_bridge.cffi.v1.BamlHandle.encode(message.handle, writer.uint32(82).fork(), q + 1).ldelim();
                    if (message.uint8arrayValue != null && Object.hasOwnProperty.call(message, "uint8arrayValue"))
                        writer.uint32(90).bytes(message.uint8arrayValue);
                    if (message.bigintValue != null && Object.hasOwnProperty.call(message, "bigintValue"))
                        writer.uint32(98).string(message.bigintValue);
                    if (message.tyValue != null && Object.hasOwnProperty.call(message, "tyValue"))
                        $root.baml_bridge.cffi.v1.BamlTy.encode(message.tyValue, writer.uint32(106).fork(), q + 1).ldelim();
                    if (message.mediaValue != null && Object.hasOwnProperty.call(message, "mediaValue"))
                        $root.baml_bridge.cffi.v1.BamlValueMedia.encode(message.mediaValue, writer.uint32(122).fork(), q + 1).ldelim();
                    if (message.promptAstValue != null && Object.hasOwnProperty.call(message, "promptAstValue"))
                        $root.baml_bridge.cffi.v1.BamlValuePromptAst.encode(message.promptAstValue, writer.uint32(130).fork(), q + 1).ldelim();
                    if (message.jsNumberValue != null && Object.hasOwnProperty.call(message, "jsNumberValue"))
                        writer.uint32(137).double(message.jsNumberValue);
                    return writer;
                };

                InboundValue.encodeDelimited = function encodeDelimited(message, writer) {
                    return this.encode(message, writer && writer.len ? writer.fork() : writer).ldelim();
                };

                InboundValue.decode = function decode(reader, length, error, long) {
                    if (!(reader instanceof $Reader))
                        reader = $Reader.create(reader);
                    if (long === undefined)
                        long = 0;
                    if (long > $Reader.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let end = length === undefined ? reader.len : reader.pos + length, message = new $root.baml_bridge.cffi.v1.InboundValue();
                    while (reader.pos < end) {
                        let tag = reader.uint32();
                        if (tag === error)
                            break;
                        switch (tag >>> 3) {
                        case 1: {
                                message.valueType = $root.baml_bridge.cffi.v1.BamlTy.decode(reader, reader.uint32(), undefined, long + 1);
                                break;
                            }
                        case 2: {
                                message.stringValue = reader.string();
                                break;
                            }
                        case 3: {
                                message.intValue = reader.int64();
                                break;
                            }
                        case 4: {
                                message.floatValue = reader.double();
                                break;
                            }
                        case 5: {
                                message.boolValue = reader.bool();
                                break;
                            }
                        case 6: {
                                message.listValue = $root.baml_bridge.cffi.v1.InboundListValue.decode(reader, reader.uint32(), undefined, long + 1);
                                break;
                            }
                        case 7: {
                                message.mapValue = $root.baml_bridge.cffi.v1.InboundMapValue.decode(reader, reader.uint32(), undefined, long + 1);
                                break;
                            }
                        case 8: {
                                message.classValue = $root.baml_bridge.cffi.v1.InboundClassValue.decode(reader, reader.uint32(), undefined, long + 1);
                                break;
                            }
                        case 9: {
                                message.enumValue = $root.baml_bridge.cffi.v1.InboundEnumValue.decode(reader, reader.uint32(), undefined, long + 1);
                                break;
                            }
                        case 10: {
                                message.handle = $root.baml_bridge.cffi.v1.BamlHandle.decode(reader, reader.uint32(), undefined, long + 1);
                                break;
                            }
                        case 11: {
                                message.uint8arrayValue = reader.bytes();
                                break;
                            }
                        case 12: {
                                message.bigintValue = reader.string();
                                break;
                            }
                        case 13: {
                                message.tyValue = $root.baml_bridge.cffi.v1.BamlTy.decode(reader, reader.uint32(), undefined, long + 1);
                                break;
                            }
                        case 15: {
                                message.mediaValue = $root.baml_bridge.cffi.v1.BamlValueMedia.decode(reader, reader.uint32(), undefined, long + 1);
                                break;
                            }
                        case 16: {
                                message.promptAstValue = $root.baml_bridge.cffi.v1.BamlValuePromptAst.decode(reader, reader.uint32(), undefined, long + 1);
                                break;
                            }
                        case 17: {
                                message.jsNumberValue = reader.double();
                                break;
                            }
                        default:
                            reader.skipType(tag & 7, long);
                            break;
                        }
                    }
                    return message;
                };

                InboundValue.decodeDelimited = function decodeDelimited(reader) {
                    if (!(reader instanceof $Reader))
                        reader = new $Reader(reader);
                    return this.decode(reader, reader.uint32());
                };

                InboundValue.verify = function verify(message, long) {
                    if (typeof message !== "object" || message === null)
                        return "object expected";
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        return "maximum nesting depth exceeded";
                    let properties = {};
                    if (message.valueType != null && message.hasOwnProperty("valueType")) {
                        let error = $root.baml_bridge.cffi.v1.BamlTy.verify(message.valueType, long + 1);
                        if (error)
                            return "valueType." + error;
                    }
                    if (message.stringValue != null && message.hasOwnProperty("stringValue")) {
                        properties.value = 1;
                        if (!$util.isString(message.stringValue))
                            return "stringValue: string expected";
                    }
                    if (message.intValue != null && message.hasOwnProperty("intValue")) {
                        if (properties.value === 1)
                            return "value: multiple values";
                        properties.value = 1;
                        if (!$util.isInteger(message.intValue) && !(message.intValue && $util.isInteger(message.intValue.low) && $util.isInteger(message.intValue.high)))
                            return "intValue: integer|Long expected";
                    }
                    if (message.floatValue != null && message.hasOwnProperty("floatValue")) {
                        if (properties.value === 1)
                            return "value: multiple values";
                        properties.value = 1;
                        if (typeof message.floatValue !== "number")
                            return "floatValue: number expected";
                    }
                    if (message.boolValue != null && message.hasOwnProperty("boolValue")) {
                        if (properties.value === 1)
                            return "value: multiple values";
                        properties.value = 1;
                        if (typeof message.boolValue !== "boolean")
                            return "boolValue: boolean expected";
                    }
                    if (message.listValue != null && message.hasOwnProperty("listValue")) {
                        if (properties.value === 1)
                            return "value: multiple values";
                        properties.value = 1;
                        {
                            let error = $root.baml_bridge.cffi.v1.InboundListValue.verify(message.listValue, long + 1);
                            if (error)
                                return "listValue." + error;
                        }
                    }
                    if (message.mapValue != null && message.hasOwnProperty("mapValue")) {
                        if (properties.value === 1)
                            return "value: multiple values";
                        properties.value = 1;
                        {
                            let error = $root.baml_bridge.cffi.v1.InboundMapValue.verify(message.mapValue, long + 1);
                            if (error)
                                return "mapValue." + error;
                        }
                    }
                    if (message.classValue != null && message.hasOwnProperty("classValue")) {
                        if (properties.value === 1)
                            return "value: multiple values";
                        properties.value = 1;
                        {
                            let error = $root.baml_bridge.cffi.v1.InboundClassValue.verify(message.classValue, long + 1);
                            if (error)
                                return "classValue." + error;
                        }
                    }
                    if (message.enumValue != null && message.hasOwnProperty("enumValue")) {
                        if (properties.value === 1)
                            return "value: multiple values";
                        properties.value = 1;
                        {
                            let error = $root.baml_bridge.cffi.v1.InboundEnumValue.verify(message.enumValue, long + 1);
                            if (error)
                                return "enumValue." + error;
                        }
                    }
                    if (message.handle != null && message.hasOwnProperty("handle")) {
                        if (properties.value === 1)
                            return "value: multiple values";
                        properties.value = 1;
                        {
                            let error = $root.baml_bridge.cffi.v1.BamlHandle.verify(message.handle, long + 1);
                            if (error)
                                return "handle." + error;
                        }
                    }
                    if (message.uint8arrayValue != null && message.hasOwnProperty("uint8arrayValue")) {
                        if (properties.value === 1)
                            return "value: multiple values";
                        properties.value = 1;
                        if (!(message.uint8arrayValue && typeof message.uint8arrayValue.length === "number" || $util.isString(message.uint8arrayValue)))
                            return "uint8arrayValue: buffer expected";
                    }
                    if (message.bigintValue != null && message.hasOwnProperty("bigintValue")) {
                        if (properties.value === 1)
                            return "value: multiple values";
                        properties.value = 1;
                        if (!$util.isString(message.bigintValue))
                            return "bigintValue: string expected";
                    }
                    if (message.tyValue != null && message.hasOwnProperty("tyValue")) {
                        if (properties.value === 1)
                            return "value: multiple values";
                        properties.value = 1;
                        {
                            let error = $root.baml_bridge.cffi.v1.BamlTy.verify(message.tyValue, long + 1);
                            if (error)
                                return "tyValue." + error;
                        }
                    }
                    if (message.mediaValue != null && message.hasOwnProperty("mediaValue")) {
                        if (properties.value === 1)
                            return "value: multiple values";
                        properties.value = 1;
                        {
                            let error = $root.baml_bridge.cffi.v1.BamlValueMedia.verify(message.mediaValue, long + 1);
                            if (error)
                                return "mediaValue." + error;
                        }
                    }
                    if (message.promptAstValue != null && message.hasOwnProperty("promptAstValue")) {
                        if (properties.value === 1)
                            return "value: multiple values";
                        properties.value = 1;
                        {
                            let error = $root.baml_bridge.cffi.v1.BamlValuePromptAst.verify(message.promptAstValue, long + 1);
                            if (error)
                                return "promptAstValue." + error;
                        }
                    }
                    if (message.jsNumberValue != null && message.hasOwnProperty("jsNumberValue")) {
                        if (properties.value === 1)
                            return "value: multiple values";
                        properties.value = 1;
                        if (typeof message.jsNumberValue !== "number")
                            return "jsNumberValue: number expected";
                    }
                    return null;
                };

                InboundValue.fromObject = function fromObject(object, long) {
                    if (object instanceof $root.baml_bridge.cffi.v1.InboundValue)
                        return object;
                    if (!$util.isObject(object))
                        throw TypeError(".baml_bridge.cffi.v1.InboundValue: object expected");
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let message = new $root.baml_bridge.cffi.v1.InboundValue();
                    if (object.valueType != null) {
                        if (!$util.isObject(object.valueType))
                            throw TypeError(".baml_bridge.cffi.v1.InboundValue.valueType: object expected");
                        message.valueType = $root.baml_bridge.cffi.v1.BamlTy.fromObject(object.valueType, long + 1);
                    }
                    if (object.stringValue != null)
                        message.stringValue = String(object.stringValue);
                    if (object.intValue != null)
                        if ($util.Long)
                            message.intValue = $util.Long.fromValue(object.intValue, false);
                        else if (typeof object.intValue === "string")
                            message.intValue = parseInt(object.intValue, 10);
                        else if (typeof object.intValue === "number")
                            message.intValue = object.intValue;
                        else if (typeof object.intValue === "object")
                            message.intValue = new $util.LongBits(object.intValue.low >>> 0, object.intValue.high >>> 0).toNumber();
                    if (object.floatValue != null)
                        message.floatValue = Number(object.floatValue);
                    if (object.boolValue != null)
                        message.boolValue = Boolean(object.boolValue);
                    if (object.listValue != null) {
                        if (!$util.isObject(object.listValue))
                            throw TypeError(".baml_bridge.cffi.v1.InboundValue.listValue: object expected");
                        message.listValue = $root.baml_bridge.cffi.v1.InboundListValue.fromObject(object.listValue, long + 1);
                    }
                    if (object.mapValue != null) {
                        if (!$util.isObject(object.mapValue))
                            throw TypeError(".baml_bridge.cffi.v1.InboundValue.mapValue: object expected");
                        message.mapValue = $root.baml_bridge.cffi.v1.InboundMapValue.fromObject(object.mapValue, long + 1);
                    }
                    if (object.classValue != null) {
                        if (!$util.isObject(object.classValue))
                            throw TypeError(".baml_bridge.cffi.v1.InboundValue.classValue: object expected");
                        message.classValue = $root.baml_bridge.cffi.v1.InboundClassValue.fromObject(object.classValue, long + 1);
                    }
                    if (object.enumValue != null) {
                        if (!$util.isObject(object.enumValue))
                            throw TypeError(".baml_bridge.cffi.v1.InboundValue.enumValue: object expected");
                        message.enumValue = $root.baml_bridge.cffi.v1.InboundEnumValue.fromObject(object.enumValue, long + 1);
                    }
                    if (object.handle != null) {
                        if (!$util.isObject(object.handle))
                            throw TypeError(".baml_bridge.cffi.v1.InboundValue.handle: object expected");
                        message.handle = $root.baml_bridge.cffi.v1.BamlHandle.fromObject(object.handle, long + 1);
                    }
                    if (object.uint8arrayValue != null)
                        if (typeof object.uint8arrayValue === "string")
                            $util.base64.decode(object.uint8arrayValue, message.uint8arrayValue = $util.newBuffer($util.base64.length(object.uint8arrayValue)), 0);
                        else if (object.uint8arrayValue.length >= 0)
                            message.uint8arrayValue = object.uint8arrayValue;
                    if (object.bigintValue != null)
                        message.bigintValue = String(object.bigintValue);
                    if (object.tyValue != null) {
                        if (!$util.isObject(object.tyValue))
                            throw TypeError(".baml_bridge.cffi.v1.InboundValue.tyValue: object expected");
                        message.tyValue = $root.baml_bridge.cffi.v1.BamlTy.fromObject(object.tyValue, long + 1);
                    }
                    if (object.mediaValue != null) {
                        if (!$util.isObject(object.mediaValue))
                            throw TypeError(".baml_bridge.cffi.v1.InboundValue.mediaValue: object expected");
                        message.mediaValue = $root.baml_bridge.cffi.v1.BamlValueMedia.fromObject(object.mediaValue, long + 1);
                    }
                    if (object.promptAstValue != null) {
                        if (!$util.isObject(object.promptAstValue))
                            throw TypeError(".baml_bridge.cffi.v1.InboundValue.promptAstValue: object expected");
                        message.promptAstValue = $root.baml_bridge.cffi.v1.BamlValuePromptAst.fromObject(object.promptAstValue, long + 1);
                    }
                    if (object.jsNumberValue != null)
                        message.jsNumberValue = Number(object.jsNumberValue);
                    return message;
                };

                InboundValue.toObject = function toObject(message, options, q) {
                    if (!options)
                        options = {};
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    let object = {};
                    if (options.defaults)
                        object.valueType = null;
                    if (message.valueType != null && message.hasOwnProperty("valueType"))
                        object.valueType = $root.baml_bridge.cffi.v1.BamlTy.toObject(message.valueType, options, q + 1);
                    if (message.stringValue != null && message.hasOwnProperty("stringValue")) {
                        object.stringValue = message.stringValue;
                        if (options.oneofs)
                            object.value = "stringValue";
                    }
                    if (message.intValue != null && message.hasOwnProperty("intValue")) {
                        if (typeof BigInt !== "undefined" && options.longs === BigInt)
                            object.intValue = typeof message.intValue === "number" ? BigInt(message.intValue) : $util.Long.fromBits(message.intValue.low >>> 0, message.intValue.high >>> 0, false).toBigInt();
                        else if (typeof message.intValue === "number")
                            object.intValue = options.longs === String ? String(message.intValue) : message.intValue;
                        else
                            object.intValue = options.longs === String ? $util.Long.prototype.toString.call(message.intValue) : options.longs === Number ? new $util.LongBits(message.intValue.low >>> 0, message.intValue.high >>> 0).toNumber() : message.intValue;
                        if (options.oneofs)
                            object.value = "intValue";
                    }
                    if (message.floatValue != null && message.hasOwnProperty("floatValue")) {
                        object.floatValue = options.json && !isFinite(message.floatValue) ? String(message.floatValue) : message.floatValue;
                        if (options.oneofs)
                            object.value = "floatValue";
                    }
                    if (message.boolValue != null && message.hasOwnProperty("boolValue")) {
                        object.boolValue = message.boolValue;
                        if (options.oneofs)
                            object.value = "boolValue";
                    }
                    if (message.listValue != null && message.hasOwnProperty("listValue")) {
                        object.listValue = $root.baml_bridge.cffi.v1.InboundListValue.toObject(message.listValue, options, q + 1);
                        if (options.oneofs)
                            object.value = "listValue";
                    }
                    if (message.mapValue != null && message.hasOwnProperty("mapValue")) {
                        object.mapValue = $root.baml_bridge.cffi.v1.InboundMapValue.toObject(message.mapValue, options, q + 1);
                        if (options.oneofs)
                            object.value = "mapValue";
                    }
                    if (message.classValue != null && message.hasOwnProperty("classValue")) {
                        object.classValue = $root.baml_bridge.cffi.v1.InboundClassValue.toObject(message.classValue, options, q + 1);
                        if (options.oneofs)
                            object.value = "classValue";
                    }
                    if (message.enumValue != null && message.hasOwnProperty("enumValue")) {
                        object.enumValue = $root.baml_bridge.cffi.v1.InboundEnumValue.toObject(message.enumValue, options, q + 1);
                        if (options.oneofs)
                            object.value = "enumValue";
                    }
                    if (message.handle != null && message.hasOwnProperty("handle")) {
                        object.handle = $root.baml_bridge.cffi.v1.BamlHandle.toObject(message.handle, options, q + 1);
                        if (options.oneofs)
                            object.value = "handle";
                    }
                    if (message.uint8arrayValue != null && message.hasOwnProperty("uint8arrayValue")) {
                        object.uint8arrayValue = options.bytes === String ? $util.base64.encode(message.uint8arrayValue, 0, message.uint8arrayValue.length) : options.bytes === Array ? Array.prototype.slice.call(message.uint8arrayValue) : message.uint8arrayValue;
                        if (options.oneofs)
                            object.value = "uint8arrayValue";
                    }
                    if (message.bigintValue != null && message.hasOwnProperty("bigintValue")) {
                        object.bigintValue = message.bigintValue;
                        if (options.oneofs)
                            object.value = "bigintValue";
                    }
                    if (message.tyValue != null && message.hasOwnProperty("tyValue")) {
                        object.tyValue = $root.baml_bridge.cffi.v1.BamlTy.toObject(message.tyValue, options, q + 1);
                        if (options.oneofs)
                            object.value = "tyValue";
                    }
                    if (message.mediaValue != null && message.hasOwnProperty("mediaValue")) {
                        object.mediaValue = $root.baml_bridge.cffi.v1.BamlValueMedia.toObject(message.mediaValue, options, q + 1);
                        if (options.oneofs)
                            object.value = "mediaValue";
                    }
                    if (message.promptAstValue != null && message.hasOwnProperty("promptAstValue")) {
                        object.promptAstValue = $root.baml_bridge.cffi.v1.BamlValuePromptAst.toObject(message.promptAstValue, options, q + 1);
                        if (options.oneofs)
                            object.value = "promptAstValue";
                    }
                    if (message.jsNumberValue != null && message.hasOwnProperty("jsNumberValue")) {
                        object.jsNumberValue = options.json && !isFinite(message.jsNumberValue) ? String(message.jsNumberValue) : message.jsNumberValue;
                        if (options.oneofs)
                            object.value = "jsNumberValue";
                    }
                    return object;
                };

                InboundValue.prototype.toJSON = function toJSON() {
                    return this.constructor.toObject(this, $protobuf.util.toJSONOptions);
                };

                InboundValue.getTypeUrl = function getTypeUrl(typeUrlPrefix) {
                    if (typeUrlPrefix === undefined) {
                        typeUrlPrefix = "type.googleapis.com";
                    }
                    return typeUrlPrefix + "/baml_bridge.cffi.v1.InboundValue";
                };

                return InboundValue;
            })();

            v1.InboundListValue = (function() {

                function InboundListValue(properties) {
                    this.values = [];
                    if (properties)
                        for (let keys = Object.keys(properties), i = 0; i < keys.length; ++i)
                            if (properties[keys[i]] != null && keys[i] !== "__proto__")
                                this[keys[i]] = properties[keys[i]];
                }

                InboundListValue.prototype.values = $util.emptyArray;

                InboundListValue.create = function create(properties) {
                    return new InboundListValue(properties);
                };

                InboundListValue.encode = function encode(message, writer, q) {
                    if (!writer)
                        writer = $Writer.create();
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    if (message.values != null && message.values.length)
                        for (let i = 0; i < message.values.length; ++i)
                            $root.baml_bridge.cffi.v1.InboundValue.encode(message.values[i], writer.uint32(10).fork(), q + 1).ldelim();
                    return writer;
                };

                InboundListValue.encodeDelimited = function encodeDelimited(message, writer) {
                    return this.encode(message, writer && writer.len ? writer.fork() : writer).ldelim();
                };

                InboundListValue.decode = function decode(reader, length, error, long) {
                    if (!(reader instanceof $Reader))
                        reader = $Reader.create(reader);
                    if (long === undefined)
                        long = 0;
                    if (long > $Reader.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let end = length === undefined ? reader.len : reader.pos + length, message = new $root.baml_bridge.cffi.v1.InboundListValue();
                    while (reader.pos < end) {
                        let tag = reader.uint32();
                        if (tag === error)
                            break;
                        switch (tag >>> 3) {
                        case 1: {
                                if (!(message.values && message.values.length))
                                    message.values = [];
                                message.values.push($root.baml_bridge.cffi.v1.InboundValue.decode(reader, reader.uint32(), undefined, long + 1));
                                break;
                            }
                        default:
                            reader.skipType(tag & 7, long);
                            break;
                        }
                    }
                    return message;
                };

                InboundListValue.decodeDelimited = function decodeDelimited(reader) {
                    if (!(reader instanceof $Reader))
                        reader = new $Reader(reader);
                    return this.decode(reader, reader.uint32());
                };

                InboundListValue.verify = function verify(message, long) {
                    if (typeof message !== "object" || message === null)
                        return "object expected";
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        return "maximum nesting depth exceeded";
                    if (message.values != null && message.hasOwnProperty("values")) {
                        if (!Array.isArray(message.values))
                            return "values: array expected";
                        for (let i = 0; i < message.values.length; ++i) {
                            let error = $root.baml_bridge.cffi.v1.InboundValue.verify(message.values[i], long + 1);
                            if (error)
                                return "values." + error;
                        }
                    }
                    return null;
                };

                InboundListValue.fromObject = function fromObject(object, long) {
                    if (object instanceof $root.baml_bridge.cffi.v1.InboundListValue)
                        return object;
                    if (!$util.isObject(object))
                        throw TypeError(".baml_bridge.cffi.v1.InboundListValue: object expected");
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let message = new $root.baml_bridge.cffi.v1.InboundListValue();
                    if (object.values) {
                        if (!Array.isArray(object.values))
                            throw TypeError(".baml_bridge.cffi.v1.InboundListValue.values: array expected");
                        message.values = [];
                        for (let i = 0; i < object.values.length; ++i) {
                            if (!$util.isObject(object.values[i]))
                                throw TypeError(".baml_bridge.cffi.v1.InboundListValue.values: object expected");
                            message.values[i] = $root.baml_bridge.cffi.v1.InboundValue.fromObject(object.values[i], long + 1);
                        }
                    }
                    return message;
                };

                InboundListValue.toObject = function toObject(message, options, q) {
                    if (!options)
                        options = {};
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    let object = {};
                    if (options.arrays || options.defaults)
                        object.values = [];
                    if (message.values && message.values.length) {
                        object.values = [];
                        for (let j = 0; j < message.values.length; ++j)
                            object.values[j] = $root.baml_bridge.cffi.v1.InboundValue.toObject(message.values[j], options, q + 1);
                    }
                    return object;
                };

                InboundListValue.prototype.toJSON = function toJSON() {
                    return this.constructor.toObject(this, $protobuf.util.toJSONOptions);
                };

                InboundListValue.getTypeUrl = function getTypeUrl(typeUrlPrefix) {
                    if (typeUrlPrefix === undefined) {
                        typeUrlPrefix = "type.googleapis.com";
                    }
                    return typeUrlPrefix + "/baml_bridge.cffi.v1.InboundListValue";
                };

                return InboundListValue;
            })();

            v1.InboundMapValue = (function() {

                function InboundMapValue(properties) {
                    this.entries = [];
                    if (properties)
                        for (let keys = Object.keys(properties), i = 0; i < keys.length; ++i)
                            if (properties[keys[i]] != null && keys[i] !== "__proto__")
                                this[keys[i]] = properties[keys[i]];
                }

                InboundMapValue.prototype.entries = $util.emptyArray;

                InboundMapValue.create = function create(properties) {
                    return new InboundMapValue(properties);
                };

                InboundMapValue.encode = function encode(message, writer, q) {
                    if (!writer)
                        writer = $Writer.create();
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    if (message.entries != null && message.entries.length)
                        for (let i = 0; i < message.entries.length; ++i)
                            $root.baml_bridge.cffi.v1.InboundMapEntry.encode(message.entries[i], writer.uint32(10).fork(), q + 1).ldelim();
                    return writer;
                };

                InboundMapValue.encodeDelimited = function encodeDelimited(message, writer) {
                    return this.encode(message, writer && writer.len ? writer.fork() : writer).ldelim();
                };

                InboundMapValue.decode = function decode(reader, length, error, long) {
                    if (!(reader instanceof $Reader))
                        reader = $Reader.create(reader);
                    if (long === undefined)
                        long = 0;
                    if (long > $Reader.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let end = length === undefined ? reader.len : reader.pos + length, message = new $root.baml_bridge.cffi.v1.InboundMapValue();
                    while (reader.pos < end) {
                        let tag = reader.uint32();
                        if (tag === error)
                            break;
                        switch (tag >>> 3) {
                        case 1: {
                                if (!(message.entries && message.entries.length))
                                    message.entries = [];
                                message.entries.push($root.baml_bridge.cffi.v1.InboundMapEntry.decode(reader, reader.uint32(), undefined, long + 1));
                                break;
                            }
                        default:
                            reader.skipType(tag & 7, long);
                            break;
                        }
                    }
                    return message;
                };

                InboundMapValue.decodeDelimited = function decodeDelimited(reader) {
                    if (!(reader instanceof $Reader))
                        reader = new $Reader(reader);
                    return this.decode(reader, reader.uint32());
                };

                InboundMapValue.verify = function verify(message, long) {
                    if (typeof message !== "object" || message === null)
                        return "object expected";
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        return "maximum nesting depth exceeded";
                    if (message.entries != null && message.hasOwnProperty("entries")) {
                        if (!Array.isArray(message.entries))
                            return "entries: array expected";
                        for (let i = 0; i < message.entries.length; ++i) {
                            let error = $root.baml_bridge.cffi.v1.InboundMapEntry.verify(message.entries[i], long + 1);
                            if (error)
                                return "entries." + error;
                        }
                    }
                    return null;
                };

                InboundMapValue.fromObject = function fromObject(object, long) {
                    if (object instanceof $root.baml_bridge.cffi.v1.InboundMapValue)
                        return object;
                    if (!$util.isObject(object))
                        throw TypeError(".baml_bridge.cffi.v1.InboundMapValue: object expected");
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let message = new $root.baml_bridge.cffi.v1.InboundMapValue();
                    if (object.entries) {
                        if (!Array.isArray(object.entries))
                            throw TypeError(".baml_bridge.cffi.v1.InboundMapValue.entries: array expected");
                        message.entries = [];
                        for (let i = 0; i < object.entries.length; ++i) {
                            if (!$util.isObject(object.entries[i]))
                                throw TypeError(".baml_bridge.cffi.v1.InboundMapValue.entries: object expected");
                            message.entries[i] = $root.baml_bridge.cffi.v1.InboundMapEntry.fromObject(object.entries[i], long + 1);
                        }
                    }
                    return message;
                };

                InboundMapValue.toObject = function toObject(message, options, q) {
                    if (!options)
                        options = {};
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    let object = {};
                    if (options.arrays || options.defaults)
                        object.entries = [];
                    if (message.entries && message.entries.length) {
                        object.entries = [];
                        for (let j = 0; j < message.entries.length; ++j)
                            object.entries[j] = $root.baml_bridge.cffi.v1.InboundMapEntry.toObject(message.entries[j], options, q + 1);
                    }
                    return object;
                };

                InboundMapValue.prototype.toJSON = function toJSON() {
                    return this.constructor.toObject(this, $protobuf.util.toJSONOptions);
                };

                InboundMapValue.getTypeUrl = function getTypeUrl(typeUrlPrefix) {
                    if (typeUrlPrefix === undefined) {
                        typeUrlPrefix = "type.googleapis.com";
                    }
                    return typeUrlPrefix + "/baml_bridge.cffi.v1.InboundMapValue";
                };

                return InboundMapValue;
            })();

            v1.InboundMapEntry = (function() {

                function InboundMapEntry(properties) {
                    if (properties)
                        for (let keys = Object.keys(properties), i = 0; i < keys.length; ++i)
                            if (properties[keys[i]] != null && keys[i] !== "__proto__")
                                this[keys[i]] = properties[keys[i]];
                }

                InboundMapEntry.prototype.stringKey = null;

                InboundMapEntry.prototype.intKey = null;

                InboundMapEntry.prototype.boolKey = null;

                InboundMapEntry.prototype.enumKey = null;

                InboundMapEntry.prototype.value = null;

                let $oneOfFields;

                Object.defineProperty(InboundMapEntry.prototype, "key", {
                    get: $util.oneOfGetter($oneOfFields = ["stringKey", "intKey", "boolKey", "enumKey"]),
                    set: $util.oneOfSetter($oneOfFields)
                });

                InboundMapEntry.create = function create(properties) {
                    return new InboundMapEntry(properties);
                };

                InboundMapEntry.encode = function encode(message, writer, q) {
                    if (!writer)
                        writer = $Writer.create();
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    if (message.stringKey != null && Object.hasOwnProperty.call(message, "stringKey"))
                        writer.uint32(10).string(message.stringKey);
                    if (message.intKey != null && Object.hasOwnProperty.call(message, "intKey"))
                        writer.uint32(16).int64(message.intKey);
                    if (message.boolKey != null && Object.hasOwnProperty.call(message, "boolKey"))
                        writer.uint32(24).bool(message.boolKey);
                    if (message.enumKey != null && Object.hasOwnProperty.call(message, "enumKey"))
                        $root.baml_bridge.cffi.v1.InboundEnumValue.encode(message.enumKey, writer.uint32(42).fork(), q + 1).ldelim();
                    if (message.value != null && Object.hasOwnProperty.call(message, "value"))
                        $root.baml_bridge.cffi.v1.InboundValue.encode(message.value, writer.uint32(50).fork(), q + 1).ldelim();
                    return writer;
                };

                InboundMapEntry.encodeDelimited = function encodeDelimited(message, writer) {
                    return this.encode(message, writer && writer.len ? writer.fork() : writer).ldelim();
                };

                InboundMapEntry.decode = function decode(reader, length, error, long) {
                    if (!(reader instanceof $Reader))
                        reader = $Reader.create(reader);
                    if (long === undefined)
                        long = 0;
                    if (long > $Reader.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let end = length === undefined ? reader.len : reader.pos + length, message = new $root.baml_bridge.cffi.v1.InboundMapEntry();
                    while (reader.pos < end) {
                        let tag = reader.uint32();
                        if (tag === error)
                            break;
                        switch (tag >>> 3) {
                        case 1: {
                                message.stringKey = reader.string();
                                break;
                            }
                        case 2: {
                                message.intKey = reader.int64();
                                break;
                            }
                        case 3: {
                                message.boolKey = reader.bool();
                                break;
                            }
                        case 5: {
                                message.enumKey = $root.baml_bridge.cffi.v1.InboundEnumValue.decode(reader, reader.uint32(), undefined, long + 1);
                                break;
                            }
                        case 6: {
                                message.value = $root.baml_bridge.cffi.v1.InboundValue.decode(reader, reader.uint32(), undefined, long + 1);
                                break;
                            }
                        default:
                            reader.skipType(tag & 7, long);
                            break;
                        }
                    }
                    return message;
                };

                InboundMapEntry.decodeDelimited = function decodeDelimited(reader) {
                    if (!(reader instanceof $Reader))
                        reader = new $Reader(reader);
                    return this.decode(reader, reader.uint32());
                };

                InboundMapEntry.verify = function verify(message, long) {
                    if (typeof message !== "object" || message === null)
                        return "object expected";
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        return "maximum nesting depth exceeded";
                    let properties = {};
                    if (message.stringKey != null && message.hasOwnProperty("stringKey")) {
                        properties.key = 1;
                        if (!$util.isString(message.stringKey))
                            return "stringKey: string expected";
                    }
                    if (message.intKey != null && message.hasOwnProperty("intKey")) {
                        if (properties.key === 1)
                            return "key: multiple values";
                        properties.key = 1;
                        if (!$util.isInteger(message.intKey) && !(message.intKey && $util.isInteger(message.intKey.low) && $util.isInteger(message.intKey.high)))
                            return "intKey: integer|Long expected";
                    }
                    if (message.boolKey != null && message.hasOwnProperty("boolKey")) {
                        if (properties.key === 1)
                            return "key: multiple values";
                        properties.key = 1;
                        if (typeof message.boolKey !== "boolean")
                            return "boolKey: boolean expected";
                    }
                    if (message.enumKey != null && message.hasOwnProperty("enumKey")) {
                        if (properties.key === 1)
                            return "key: multiple values";
                        properties.key = 1;
                        {
                            let error = $root.baml_bridge.cffi.v1.InboundEnumValue.verify(message.enumKey, long + 1);
                            if (error)
                                return "enumKey." + error;
                        }
                    }
                    if (message.value != null && message.hasOwnProperty("value")) {
                        let error = $root.baml_bridge.cffi.v1.InboundValue.verify(message.value, long + 1);
                        if (error)
                            return "value." + error;
                    }
                    return null;
                };

                InboundMapEntry.fromObject = function fromObject(object, long) {
                    if (object instanceof $root.baml_bridge.cffi.v1.InboundMapEntry)
                        return object;
                    if (!$util.isObject(object))
                        throw TypeError(".baml_bridge.cffi.v1.InboundMapEntry: object expected");
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let message = new $root.baml_bridge.cffi.v1.InboundMapEntry();
                    if (object.stringKey != null)
                        message.stringKey = String(object.stringKey);
                    if (object.intKey != null)
                        if ($util.Long)
                            message.intKey = $util.Long.fromValue(object.intKey, false);
                        else if (typeof object.intKey === "string")
                            message.intKey = parseInt(object.intKey, 10);
                        else if (typeof object.intKey === "number")
                            message.intKey = object.intKey;
                        else if (typeof object.intKey === "object")
                            message.intKey = new $util.LongBits(object.intKey.low >>> 0, object.intKey.high >>> 0).toNumber();
                    if (object.boolKey != null)
                        message.boolKey = Boolean(object.boolKey);
                    if (object.enumKey != null) {
                        if (!$util.isObject(object.enumKey))
                            throw TypeError(".baml_bridge.cffi.v1.InboundMapEntry.enumKey: object expected");
                        message.enumKey = $root.baml_bridge.cffi.v1.InboundEnumValue.fromObject(object.enumKey, long + 1);
                    }
                    if (object.value != null) {
                        if (!$util.isObject(object.value))
                            throw TypeError(".baml_bridge.cffi.v1.InboundMapEntry.value: object expected");
                        message.value = $root.baml_bridge.cffi.v1.InboundValue.fromObject(object.value, long + 1);
                    }
                    return message;
                };

                InboundMapEntry.toObject = function toObject(message, options, q) {
                    if (!options)
                        options = {};
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    let object = {};
                    if (options.defaults)
                        object.value = null;
                    if (message.stringKey != null && message.hasOwnProperty("stringKey")) {
                        object.stringKey = message.stringKey;
                        if (options.oneofs)
                            object.key = "stringKey";
                    }
                    if (message.intKey != null && message.hasOwnProperty("intKey")) {
                        if (typeof BigInt !== "undefined" && options.longs === BigInt)
                            object.intKey = typeof message.intKey === "number" ? BigInt(message.intKey) : $util.Long.fromBits(message.intKey.low >>> 0, message.intKey.high >>> 0, false).toBigInt();
                        else if (typeof message.intKey === "number")
                            object.intKey = options.longs === String ? String(message.intKey) : message.intKey;
                        else
                            object.intKey = options.longs === String ? $util.Long.prototype.toString.call(message.intKey) : options.longs === Number ? new $util.LongBits(message.intKey.low >>> 0, message.intKey.high >>> 0).toNumber() : message.intKey;
                        if (options.oneofs)
                            object.key = "intKey";
                    }
                    if (message.boolKey != null && message.hasOwnProperty("boolKey")) {
                        object.boolKey = message.boolKey;
                        if (options.oneofs)
                            object.key = "boolKey";
                    }
                    if (message.enumKey != null && message.hasOwnProperty("enumKey")) {
                        object.enumKey = $root.baml_bridge.cffi.v1.InboundEnumValue.toObject(message.enumKey, options, q + 1);
                        if (options.oneofs)
                            object.key = "enumKey";
                    }
                    if (message.value != null && message.hasOwnProperty("value"))
                        object.value = $root.baml_bridge.cffi.v1.InboundValue.toObject(message.value, options, q + 1);
                    return object;
                };

                InboundMapEntry.prototype.toJSON = function toJSON() {
                    return this.constructor.toObject(this, $protobuf.util.toJSONOptions);
                };

                InboundMapEntry.getTypeUrl = function getTypeUrl(typeUrlPrefix) {
                    if (typeUrlPrefix === undefined) {
                        typeUrlPrefix = "type.googleapis.com";
                    }
                    return typeUrlPrefix + "/baml_bridge.cffi.v1.InboundMapEntry";
                };

                return InboundMapEntry;
            })();

            v1.InboundClassValue = (function() {

                function InboundClassValue(properties) {
                    this.fields = [];
                    if (properties)
                        for (let keys = Object.keys(properties), i = 0; i < keys.length; ++i)
                            if (properties[keys[i]] != null && keys[i] !== "__proto__")
                                this[keys[i]] = properties[keys[i]];
                }

                InboundClassValue.prototype.fields = $util.emptyArray;

                InboundClassValue.create = function create(properties) {
                    return new InboundClassValue(properties);
                };

                InboundClassValue.encode = function encode(message, writer, q) {
                    if (!writer)
                        writer = $Writer.create();
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    if (message.fields != null && message.fields.length)
                        for (let i = 0; i < message.fields.length; ++i)
                            $root.baml_bridge.cffi.v1.InboundMapEntry.encode(message.fields[i], writer.uint32(18).fork(), q + 1).ldelim();
                    return writer;
                };

                InboundClassValue.encodeDelimited = function encodeDelimited(message, writer) {
                    return this.encode(message, writer && writer.len ? writer.fork() : writer).ldelim();
                };

                InboundClassValue.decode = function decode(reader, length, error, long) {
                    if (!(reader instanceof $Reader))
                        reader = $Reader.create(reader);
                    if (long === undefined)
                        long = 0;
                    if (long > $Reader.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let end = length === undefined ? reader.len : reader.pos + length, message = new $root.baml_bridge.cffi.v1.InboundClassValue();
                    while (reader.pos < end) {
                        let tag = reader.uint32();
                        if (tag === error)
                            break;
                        switch (tag >>> 3) {
                        case 2: {
                                if (!(message.fields && message.fields.length))
                                    message.fields = [];
                                message.fields.push($root.baml_bridge.cffi.v1.InboundMapEntry.decode(reader, reader.uint32(), undefined, long + 1));
                                break;
                            }
                        default:
                            reader.skipType(tag & 7, long);
                            break;
                        }
                    }
                    return message;
                };

                InboundClassValue.decodeDelimited = function decodeDelimited(reader) {
                    if (!(reader instanceof $Reader))
                        reader = new $Reader(reader);
                    return this.decode(reader, reader.uint32());
                };

                InboundClassValue.verify = function verify(message, long) {
                    if (typeof message !== "object" || message === null)
                        return "object expected";
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        return "maximum nesting depth exceeded";
                    if (message.fields != null && message.hasOwnProperty("fields")) {
                        if (!Array.isArray(message.fields))
                            return "fields: array expected";
                        for (let i = 0; i < message.fields.length; ++i) {
                            let error = $root.baml_bridge.cffi.v1.InboundMapEntry.verify(message.fields[i], long + 1);
                            if (error)
                                return "fields." + error;
                        }
                    }
                    return null;
                };

                InboundClassValue.fromObject = function fromObject(object, long) {
                    if (object instanceof $root.baml_bridge.cffi.v1.InboundClassValue)
                        return object;
                    if (!$util.isObject(object))
                        throw TypeError(".baml_bridge.cffi.v1.InboundClassValue: object expected");
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let message = new $root.baml_bridge.cffi.v1.InboundClassValue();
                    if (object.fields) {
                        if (!Array.isArray(object.fields))
                            throw TypeError(".baml_bridge.cffi.v1.InboundClassValue.fields: array expected");
                        message.fields = [];
                        for (let i = 0; i < object.fields.length; ++i) {
                            if (!$util.isObject(object.fields[i]))
                                throw TypeError(".baml_bridge.cffi.v1.InboundClassValue.fields: object expected");
                            message.fields[i] = $root.baml_bridge.cffi.v1.InboundMapEntry.fromObject(object.fields[i], long + 1);
                        }
                    }
                    return message;
                };

                InboundClassValue.toObject = function toObject(message, options, q) {
                    if (!options)
                        options = {};
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    let object = {};
                    if (options.arrays || options.defaults)
                        object.fields = [];
                    if (message.fields && message.fields.length) {
                        object.fields = [];
                        for (let j = 0; j < message.fields.length; ++j)
                            object.fields[j] = $root.baml_bridge.cffi.v1.InboundMapEntry.toObject(message.fields[j], options, q + 1);
                    }
                    return object;
                };

                InboundClassValue.prototype.toJSON = function toJSON() {
                    return this.constructor.toObject(this, $protobuf.util.toJSONOptions);
                };

                InboundClassValue.getTypeUrl = function getTypeUrl(typeUrlPrefix) {
                    if (typeUrlPrefix === undefined) {
                        typeUrlPrefix = "type.googleapis.com";
                    }
                    return typeUrlPrefix + "/baml_bridge.cffi.v1.InboundClassValue";
                };

                return InboundClassValue;
            })();

            v1.InboundEnumValue = (function() {

                function InboundEnumValue(properties) {
                    if (properties)
                        for (let keys = Object.keys(properties), i = 0; i < keys.length; ++i)
                            if (properties[keys[i]] != null && keys[i] !== "__proto__")
                                this[keys[i]] = properties[keys[i]];
                }

                InboundEnumValue.prototype.name = "";

                InboundEnumValue.prototype.value = "";

                InboundEnumValue.create = function create(properties) {
                    return new InboundEnumValue(properties);
                };

                InboundEnumValue.encode = function encode(message, writer, q) {
                    if (!writer)
                        writer = $Writer.create();
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    if (message.name != null && Object.hasOwnProperty.call(message, "name"))
                        writer.uint32(10).string(message.name);
                    if (message.value != null && Object.hasOwnProperty.call(message, "value"))
                        writer.uint32(18).string(message.value);
                    return writer;
                };

                InboundEnumValue.encodeDelimited = function encodeDelimited(message, writer) {
                    return this.encode(message, writer && writer.len ? writer.fork() : writer).ldelim();
                };

                InboundEnumValue.decode = function decode(reader, length, error, long) {
                    if (!(reader instanceof $Reader))
                        reader = $Reader.create(reader);
                    if (long === undefined)
                        long = 0;
                    if (long > $Reader.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let end = length === undefined ? reader.len : reader.pos + length, message = new $root.baml_bridge.cffi.v1.InboundEnumValue();
                    while (reader.pos < end) {
                        let tag = reader.uint32();
                        if (tag === error)
                            break;
                        switch (tag >>> 3) {
                        case 1: {
                                message.name = reader.string();
                                break;
                            }
                        case 2: {
                                message.value = reader.string();
                                break;
                            }
                        default:
                            reader.skipType(tag & 7, long);
                            break;
                        }
                    }
                    return message;
                };

                InboundEnumValue.decodeDelimited = function decodeDelimited(reader) {
                    if (!(reader instanceof $Reader))
                        reader = new $Reader(reader);
                    return this.decode(reader, reader.uint32());
                };

                InboundEnumValue.verify = function verify(message, long) {
                    if (typeof message !== "object" || message === null)
                        return "object expected";
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        return "maximum nesting depth exceeded";
                    if (message.name != null && message.hasOwnProperty("name"))
                        if (!$util.isString(message.name))
                            return "name: string expected";
                    if (message.value != null && message.hasOwnProperty("value"))
                        if (!$util.isString(message.value))
                            return "value: string expected";
                    return null;
                };

                InboundEnumValue.fromObject = function fromObject(object, long) {
                    if (object instanceof $root.baml_bridge.cffi.v1.InboundEnumValue)
                        return object;
                    if (!$util.isObject(object))
                        throw TypeError(".baml_bridge.cffi.v1.InboundEnumValue: object expected");
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let message = new $root.baml_bridge.cffi.v1.InboundEnumValue();
                    if (object.name != null)
                        message.name = String(object.name);
                    if (object.value != null)
                        message.value = String(object.value);
                    return message;
                };

                InboundEnumValue.toObject = function toObject(message, options, q) {
                    if (!options)
                        options = {};
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    let object = {};
                    if (options.defaults) {
                        object.name = "";
                        object.value = "";
                    }
                    if (message.name != null && message.hasOwnProperty("name"))
                        object.name = message.name;
                    if (message.value != null && message.hasOwnProperty("value"))
                        object.value = message.value;
                    return object;
                };

                InboundEnumValue.prototype.toJSON = function toJSON() {
                    return this.constructor.toObject(this, $protobuf.util.toJSONOptions);
                };

                InboundEnumValue.getTypeUrl = function getTypeUrl(typeUrlPrefix) {
                    if (typeUrlPrefix === undefined) {
                        typeUrlPrefix = "type.googleapis.com";
                    }
                    return typeUrlPrefix + "/baml_bridge.cffi.v1.InboundEnumValue";
                };

                return InboundEnumValue;
            })();

            v1.BamlTyArg = (function() {

                function BamlTyArg(properties) {
                    if (properties)
                        for (let keys = Object.keys(properties), i = 0; i < keys.length; ++i)
                            if (properties[keys[i]] != null && keys[i] !== "__proto__")
                                this[keys[i]] = properties[keys[i]];
                }

                BamlTyArg.prototype.typeVar = "";

                BamlTyArg.prototype.typeValue = null;

                BamlTyArg.create = function create(properties) {
                    return new BamlTyArg(properties);
                };

                BamlTyArg.encode = function encode(message, writer, q) {
                    if (!writer)
                        writer = $Writer.create();
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    if (message.typeVar != null && Object.hasOwnProperty.call(message, "typeVar"))
                        writer.uint32(10).string(message.typeVar);
                    if (message.typeValue != null && Object.hasOwnProperty.call(message, "typeValue"))
                        $root.baml_bridge.cffi.v1.BamlTy.encode(message.typeValue, writer.uint32(18).fork(), q + 1).ldelim();
                    return writer;
                };

                BamlTyArg.encodeDelimited = function encodeDelimited(message, writer) {
                    return this.encode(message, writer && writer.len ? writer.fork() : writer).ldelim();
                };

                BamlTyArg.decode = function decode(reader, length, error, long) {
                    if (!(reader instanceof $Reader))
                        reader = $Reader.create(reader);
                    if (long === undefined)
                        long = 0;
                    if (long > $Reader.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let end = length === undefined ? reader.len : reader.pos + length, message = new $root.baml_bridge.cffi.v1.BamlTyArg();
                    while (reader.pos < end) {
                        let tag = reader.uint32();
                        if (tag === error)
                            break;
                        switch (tag >>> 3) {
                        case 1: {
                                message.typeVar = reader.string();
                                break;
                            }
                        case 2: {
                                message.typeValue = $root.baml_bridge.cffi.v1.BamlTy.decode(reader, reader.uint32(), undefined, long + 1);
                                break;
                            }
                        default:
                            reader.skipType(tag & 7, long);
                            break;
                        }
                    }
                    return message;
                };

                BamlTyArg.decodeDelimited = function decodeDelimited(reader) {
                    if (!(reader instanceof $Reader))
                        reader = new $Reader(reader);
                    return this.decode(reader, reader.uint32());
                };

                BamlTyArg.verify = function verify(message, long) {
                    if (typeof message !== "object" || message === null)
                        return "object expected";
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        return "maximum nesting depth exceeded";
                    if (message.typeVar != null && message.hasOwnProperty("typeVar"))
                        if (!$util.isString(message.typeVar))
                            return "typeVar: string expected";
                    if (message.typeValue != null && message.hasOwnProperty("typeValue")) {
                        let error = $root.baml_bridge.cffi.v1.BamlTy.verify(message.typeValue, long + 1);
                        if (error)
                            return "typeValue." + error;
                    }
                    return null;
                };

                BamlTyArg.fromObject = function fromObject(object, long) {
                    if (object instanceof $root.baml_bridge.cffi.v1.BamlTyArg)
                        return object;
                    if (!$util.isObject(object))
                        throw TypeError(".baml_bridge.cffi.v1.BamlTyArg: object expected");
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let message = new $root.baml_bridge.cffi.v1.BamlTyArg();
                    if (object.typeVar != null)
                        message.typeVar = String(object.typeVar);
                    if (object.typeValue != null) {
                        if (!$util.isObject(object.typeValue))
                            throw TypeError(".baml_bridge.cffi.v1.BamlTyArg.typeValue: object expected");
                        message.typeValue = $root.baml_bridge.cffi.v1.BamlTy.fromObject(object.typeValue, long + 1);
                    }
                    return message;
                };

                BamlTyArg.toObject = function toObject(message, options, q) {
                    if (!options)
                        options = {};
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    let object = {};
                    if (options.defaults) {
                        object.typeVar = "";
                        object.typeValue = null;
                    }
                    if (message.typeVar != null && message.hasOwnProperty("typeVar"))
                        object.typeVar = message.typeVar;
                    if (message.typeValue != null && message.hasOwnProperty("typeValue"))
                        object.typeValue = $root.baml_bridge.cffi.v1.BamlTy.toObject(message.typeValue, options, q + 1);
                    return object;
                };

                BamlTyArg.prototype.toJSON = function toJSON() {
                    return this.constructor.toObject(this, $protobuf.util.toJSONOptions);
                };

                BamlTyArg.getTypeUrl = function getTypeUrl(typeUrlPrefix) {
                    if (typeUrlPrefix === undefined) {
                        typeUrlPrefix = "type.googleapis.com";
                    }
                    return typeUrlPrefix + "/baml_bridge.cffi.v1.BamlTyArg";
                };

                return BamlTyArg;
            })();

            v1.CallFunctionArgs = (function() {

                function CallFunctionArgs(properties) {
                    this.kwargs = [];
                    this.typeArgs = [];
                    if (properties)
                        for (let keys = Object.keys(properties), i = 0; i < keys.length; ++i)
                            if (properties[keys[i]] != null && keys[i] !== "__proto__")
                                this[keys[i]] = properties[keys[i]];
                }

                CallFunctionArgs.prototype.kwargs = $util.emptyArray;

                CallFunctionArgs.prototype.callId = $util.Long ? $util.Long.fromBits(0,0,true) : 0;

                CallFunctionArgs.prototype.typeArgs = $util.emptyArray;

                CallFunctionArgs.prototype.functionName = null;

                CallFunctionArgs.prototype.functionHandle = null;

                CallFunctionArgs.prototype.invocation = null;

                let $oneOfFields;

                Object.defineProperty(CallFunctionArgs.prototype, "callTarget", {
                    get: $util.oneOfGetter($oneOfFields = ["functionName", "functionHandle"]),
                    set: $util.oneOfSetter($oneOfFields)
                });

                CallFunctionArgs.create = function create(properties) {
                    return new CallFunctionArgs(properties);
                };

                CallFunctionArgs.encode = function encode(message, writer, q) {
                    if (!writer)
                        writer = $Writer.create();
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    if (message.kwargs != null && message.kwargs.length)
                        for (let i = 0; i < message.kwargs.length; ++i)
                            $root.baml_bridge.cffi.v1.InboundMapEntry.encode(message.kwargs[i], writer.uint32(10).fork(), q + 1).ldelim();
                    if (message.callId != null && Object.hasOwnProperty.call(message, "callId"))
                        writer.uint32(16).uint64(message.callId);
                    if (message.typeArgs != null && message.typeArgs.length)
                        for (let i = 0; i < message.typeArgs.length; ++i)
                            $root.baml_bridge.cffi.v1.BamlTyArg.encode(message.typeArgs[i], writer.uint32(26).fork(), q + 1).ldelim();
                    if (message.functionName != null && Object.hasOwnProperty.call(message, "functionName"))
                        writer.uint32(34).string(message.functionName);
                    if (message.functionHandle != null && Object.hasOwnProperty.call(message, "functionHandle"))
                        writer.uint32(40).uint64(message.functionHandle);
                    if (message.invocation != null && Object.hasOwnProperty.call(message, "invocation"))
                        $root.baml_bridge.cffi.v1.InvocationOptions.encode(message.invocation, writer.uint32(50).fork(), q + 1).ldelim();
                    return writer;
                };

                CallFunctionArgs.encodeDelimited = function encodeDelimited(message, writer) {
                    return this.encode(message, writer && writer.len ? writer.fork() : writer).ldelim();
                };

                CallFunctionArgs.decode = function decode(reader, length, error, long) {
                    if (!(reader instanceof $Reader))
                        reader = $Reader.create(reader);
                    if (long === undefined)
                        long = 0;
                    if (long > $Reader.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let end = length === undefined ? reader.len : reader.pos + length, message = new $root.baml_bridge.cffi.v1.CallFunctionArgs();
                    while (reader.pos < end) {
                        let tag = reader.uint32();
                        if (tag === error)
                            break;
                        switch (tag >>> 3) {
                        case 1: {
                                if (!(message.kwargs && message.kwargs.length))
                                    message.kwargs = [];
                                message.kwargs.push($root.baml_bridge.cffi.v1.InboundMapEntry.decode(reader, reader.uint32(), undefined, long + 1));
                                break;
                            }
                        case 2: {
                                message.callId = reader.uint64();
                                break;
                            }
                        case 3: {
                                if (!(message.typeArgs && message.typeArgs.length))
                                    message.typeArgs = [];
                                message.typeArgs.push($root.baml_bridge.cffi.v1.BamlTyArg.decode(reader, reader.uint32(), undefined, long + 1));
                                break;
                            }
                        case 4: {
                                message.functionName = reader.string();
                                break;
                            }
                        case 5: {
                                message.functionHandle = reader.uint64();
                                break;
                            }
                        case 6: {
                                message.invocation = $root.baml_bridge.cffi.v1.InvocationOptions.decode(reader, reader.uint32(), undefined, long + 1);
                                break;
                            }
                        default:
                            reader.skipType(tag & 7, long);
                            break;
                        }
                    }
                    return message;
                };

                CallFunctionArgs.decodeDelimited = function decodeDelimited(reader) {
                    if (!(reader instanceof $Reader))
                        reader = new $Reader(reader);
                    return this.decode(reader, reader.uint32());
                };

                CallFunctionArgs.verify = function verify(message, long) {
                    if (typeof message !== "object" || message === null)
                        return "object expected";
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        return "maximum nesting depth exceeded";
                    let properties = {};
                    if (message.kwargs != null && message.hasOwnProperty("kwargs")) {
                        if (!Array.isArray(message.kwargs))
                            return "kwargs: array expected";
                        for (let i = 0; i < message.kwargs.length; ++i) {
                            let error = $root.baml_bridge.cffi.v1.InboundMapEntry.verify(message.kwargs[i], long + 1);
                            if (error)
                                return "kwargs." + error;
                        }
                    }
                    if (message.callId != null && message.hasOwnProperty("callId"))
                        if (!$util.isInteger(message.callId) && !(message.callId && $util.isInteger(message.callId.low) && $util.isInteger(message.callId.high)))
                            return "callId: integer|Long expected";
                    if (message.typeArgs != null && message.hasOwnProperty("typeArgs")) {
                        if (!Array.isArray(message.typeArgs))
                            return "typeArgs: array expected";
                        for (let i = 0; i < message.typeArgs.length; ++i) {
                            let error = $root.baml_bridge.cffi.v1.BamlTyArg.verify(message.typeArgs[i], long + 1);
                            if (error)
                                return "typeArgs." + error;
                        }
                    }
                    if (message.functionName != null && message.hasOwnProperty("functionName")) {
                        properties.callTarget = 1;
                        if (!$util.isString(message.functionName))
                            return "functionName: string expected";
                    }
                    if (message.functionHandle != null && message.hasOwnProperty("functionHandle")) {
                        if (properties.callTarget === 1)
                            return "callTarget: multiple values";
                        properties.callTarget = 1;
                        if (!$util.isInteger(message.functionHandle) && !(message.functionHandle && $util.isInteger(message.functionHandle.low) && $util.isInteger(message.functionHandle.high)))
                            return "functionHandle: integer|Long expected";
                    }
                    if (message.invocation != null && message.hasOwnProperty("invocation")) {
                        let error = $root.baml_bridge.cffi.v1.InvocationOptions.verify(message.invocation, long + 1);
                        if (error)
                            return "invocation." + error;
                    }
                    return null;
                };

                CallFunctionArgs.fromObject = function fromObject(object, long) {
                    if (object instanceof $root.baml_bridge.cffi.v1.CallFunctionArgs)
                        return object;
                    if (!$util.isObject(object))
                        throw TypeError(".baml_bridge.cffi.v1.CallFunctionArgs: object expected");
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let message = new $root.baml_bridge.cffi.v1.CallFunctionArgs();
                    if (object.kwargs) {
                        if (!Array.isArray(object.kwargs))
                            throw TypeError(".baml_bridge.cffi.v1.CallFunctionArgs.kwargs: array expected");
                        message.kwargs = [];
                        for (let i = 0; i < object.kwargs.length; ++i) {
                            if (!$util.isObject(object.kwargs[i]))
                                throw TypeError(".baml_bridge.cffi.v1.CallFunctionArgs.kwargs: object expected");
                            message.kwargs[i] = $root.baml_bridge.cffi.v1.InboundMapEntry.fromObject(object.kwargs[i], long + 1);
                        }
                    }
                    if (object.callId != null)
                        if ($util.Long)
                            message.callId = $util.Long.fromValue(object.callId, true);
                        else if (typeof object.callId === "string")
                            message.callId = parseInt(object.callId, 10);
                        else if (typeof object.callId === "number")
                            message.callId = object.callId;
                        else if (typeof object.callId === "object")
                            message.callId = new $util.LongBits(object.callId.low >>> 0, object.callId.high >>> 0).toNumber(true);
                    if (object.typeArgs) {
                        if (!Array.isArray(object.typeArgs))
                            throw TypeError(".baml_bridge.cffi.v1.CallFunctionArgs.typeArgs: array expected");
                        message.typeArgs = [];
                        for (let i = 0; i < object.typeArgs.length; ++i) {
                            if (!$util.isObject(object.typeArgs[i]))
                                throw TypeError(".baml_bridge.cffi.v1.CallFunctionArgs.typeArgs: object expected");
                            message.typeArgs[i] = $root.baml_bridge.cffi.v1.BamlTyArg.fromObject(object.typeArgs[i], long + 1);
                        }
                    }
                    if (object.functionName != null)
                        message.functionName = String(object.functionName);
                    if (object.functionHandle != null)
                        if ($util.Long)
                            message.functionHandle = $util.Long.fromValue(object.functionHandle, true);
                        else if (typeof object.functionHandle === "string")
                            message.functionHandle = parseInt(object.functionHandle, 10);
                        else if (typeof object.functionHandle === "number")
                            message.functionHandle = object.functionHandle;
                        else if (typeof object.functionHandle === "object")
                            message.functionHandle = new $util.LongBits(object.functionHandle.low >>> 0, object.functionHandle.high >>> 0).toNumber(true);
                    if (object.invocation != null) {
                        if (!$util.isObject(object.invocation))
                            throw TypeError(".baml_bridge.cffi.v1.CallFunctionArgs.invocation: object expected");
                        message.invocation = $root.baml_bridge.cffi.v1.InvocationOptions.fromObject(object.invocation, long + 1);
                    }
                    return message;
                };

                CallFunctionArgs.toObject = function toObject(message, options, q) {
                    if (!options)
                        options = {};
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    let object = {};
                    if (options.arrays || options.defaults) {
                        object.kwargs = [];
                        object.typeArgs = [];
                    }
                    if (options.defaults) {
                        if ($util.Long) {
                            let long = new $util.Long(0, 0, true);
                            object.callId = options.longs === String ? long.toString() : options.longs === Number ? long.toNumber() : typeof BigInt !== "undefined" && options.longs === BigInt ? long.toBigInt() : long;
                        } else
                            object.callId = options.longs === String ? "0" : typeof BigInt !== "undefined" && options.longs === BigInt ? BigInt("0") : 0;
                        object.invocation = null;
                    }
                    if (message.kwargs && message.kwargs.length) {
                        object.kwargs = [];
                        for (let j = 0; j < message.kwargs.length; ++j)
                            object.kwargs[j] = $root.baml_bridge.cffi.v1.InboundMapEntry.toObject(message.kwargs[j], options, q + 1);
                    }
                    if (message.callId != null && message.hasOwnProperty("callId"))
                        if (typeof BigInt !== "undefined" && options.longs === BigInt)
                            object.callId = typeof message.callId === "number" ? BigInt(message.callId) : $util.Long.fromBits(message.callId.low >>> 0, message.callId.high >>> 0, true).toBigInt();
                        else if (typeof message.callId === "number")
                            object.callId = options.longs === String ? String(message.callId) : message.callId;
                        else
                            object.callId = options.longs === String ? $util.Long.prototype.toString.call(message.callId) : options.longs === Number ? new $util.LongBits(message.callId.low >>> 0, message.callId.high >>> 0).toNumber(true) : message.callId;
                    if (message.typeArgs && message.typeArgs.length) {
                        object.typeArgs = [];
                        for (let j = 0; j < message.typeArgs.length; ++j)
                            object.typeArgs[j] = $root.baml_bridge.cffi.v1.BamlTyArg.toObject(message.typeArgs[j], options, q + 1);
                    }
                    if (message.functionName != null && message.hasOwnProperty("functionName")) {
                        object.functionName = message.functionName;
                        if (options.oneofs)
                            object.callTarget = "functionName";
                    }
                    if (message.functionHandle != null && message.hasOwnProperty("functionHandle")) {
                        if (typeof BigInt !== "undefined" && options.longs === BigInt)
                            object.functionHandle = typeof message.functionHandle === "number" ? BigInt(message.functionHandle) : $util.Long.fromBits(message.functionHandle.low >>> 0, message.functionHandle.high >>> 0, true).toBigInt();
                        else if (typeof message.functionHandle === "number")
                            object.functionHandle = options.longs === String ? String(message.functionHandle) : message.functionHandle;
                        else
                            object.functionHandle = options.longs === String ? $util.Long.prototype.toString.call(message.functionHandle) : options.longs === Number ? new $util.LongBits(message.functionHandle.low >>> 0, message.functionHandle.high >>> 0).toNumber(true) : message.functionHandle;
                        if (options.oneofs)
                            object.callTarget = "functionHandle";
                    }
                    if (message.invocation != null && message.hasOwnProperty("invocation"))
                        object.invocation = $root.baml_bridge.cffi.v1.InvocationOptions.toObject(message.invocation, options, q + 1);
                    return object;
                };

                CallFunctionArgs.prototype.toJSON = function toJSON() {
                    return this.constructor.toObject(this, $protobuf.util.toJSONOptions);
                };

                CallFunctionArgs.getTypeUrl = function getTypeUrl(typeUrlPrefix) {
                    if (typeUrlPrefix === undefined) {
                        typeUrlPrefix = "type.googleapis.com";
                    }
                    return typeUrlPrefix + "/baml_bridge.cffi.v1.CallFunctionArgs";
                };

                return CallFunctionArgs;
            })();

            v1.InvocationOptions = (function() {

                function InvocationOptions(properties) {
                    if (properties)
                        for (let keys = Object.keys(properties), i = 0; i < keys.length; ++i)
                            if (properties[keys[i]] != null && keys[i] !== "__proto__")
                                this[keys[i]] = properties[keys[i]];
                }

                InvocationOptions.prototype.trace = null;

                InvocationOptions.prototype.cancel = null;

                InvocationOptions.prototype.deadlineNs = null;

                InvocationOptions.prototype.inheritedState = $util.Long ? $util.Long.fromBits(0,0,true) : 0;

                InvocationOptions.prototype.hostEnvironment = $util.Long ? $util.Long.fromBits(0,0,true) : 0;

                let $oneOfFields;

                Object.defineProperty(InvocationOptions.prototype, "_deadlineNs", {
                    get: $util.oneOfGetter($oneOfFields = ["deadlineNs"]),
                    set: $util.oneOfSetter($oneOfFields)
                });

                InvocationOptions.create = function create(properties) {
                    return new InvocationOptions(properties);
                };

                InvocationOptions.encode = function encode(message, writer, q) {
                    if (!writer)
                        writer = $Writer.create();
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    if (message.trace != null && Object.hasOwnProperty.call(message, "trace"))
                        $root.baml_bridge.cffi.v1.TraceSelection.encode(message.trace, writer.uint32(10).fork(), q + 1).ldelim();
                    if (message.cancel != null && Object.hasOwnProperty.call(message, "cancel"))
                        $root.baml_bridge.cffi.v1.InboundValue.encode(message.cancel, writer.uint32(18).fork(), q + 1).ldelim();
                    if (message.deadlineNs != null && Object.hasOwnProperty.call(message, "deadlineNs"))
                        writer.uint32(24).uint64(message.deadlineNs);
                    if (message.inheritedState != null && Object.hasOwnProperty.call(message, "inheritedState"))
                        writer.uint32(32).uint64(message.inheritedState);
                    if (message.hostEnvironment != null && Object.hasOwnProperty.call(message, "hostEnvironment"))
                        writer.uint32(40).uint64(message.hostEnvironment);
                    return writer;
                };

                InvocationOptions.encodeDelimited = function encodeDelimited(message, writer) {
                    return this.encode(message, writer && writer.len ? writer.fork() : writer).ldelim();
                };

                InvocationOptions.decode = function decode(reader, length, error, long) {
                    if (!(reader instanceof $Reader))
                        reader = $Reader.create(reader);
                    if (long === undefined)
                        long = 0;
                    if (long > $Reader.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let end = length === undefined ? reader.len : reader.pos + length, message = new $root.baml_bridge.cffi.v1.InvocationOptions();
                    while (reader.pos < end) {
                        let tag = reader.uint32();
                        if (tag === error)
                            break;
                        switch (tag >>> 3) {
                        case 1: {
                                message.trace = $root.baml_bridge.cffi.v1.TraceSelection.decode(reader, reader.uint32(), undefined, long + 1);
                                break;
                            }
                        case 2: {
                                message.cancel = $root.baml_bridge.cffi.v1.InboundValue.decode(reader, reader.uint32(), undefined, long + 1);
                                break;
                            }
                        case 3: {
                                message.deadlineNs = reader.uint64();
                                break;
                            }
                        case 4: {
                                message.inheritedState = reader.uint64();
                                break;
                            }
                        case 5: {
                                message.hostEnvironment = reader.uint64();
                                break;
                            }
                        default:
                            reader.skipType(tag & 7, long);
                            break;
                        }
                    }
                    return message;
                };

                InvocationOptions.decodeDelimited = function decodeDelimited(reader) {
                    if (!(reader instanceof $Reader))
                        reader = new $Reader(reader);
                    return this.decode(reader, reader.uint32());
                };

                InvocationOptions.verify = function verify(message, long) {
                    if (typeof message !== "object" || message === null)
                        return "object expected";
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        return "maximum nesting depth exceeded";
                    let properties = {};
                    if (message.trace != null && message.hasOwnProperty("trace")) {
                        let error = $root.baml_bridge.cffi.v1.TraceSelection.verify(message.trace, long + 1);
                        if (error)
                            return "trace." + error;
                    }
                    if (message.cancel != null && message.hasOwnProperty("cancel")) {
                        let error = $root.baml_bridge.cffi.v1.InboundValue.verify(message.cancel, long + 1);
                        if (error)
                            return "cancel." + error;
                    }
                    if (message.deadlineNs != null && message.hasOwnProperty("deadlineNs")) {
                        properties._deadlineNs = 1;
                        if (!$util.isInteger(message.deadlineNs) && !(message.deadlineNs && $util.isInteger(message.deadlineNs.low) && $util.isInteger(message.deadlineNs.high)))
                            return "deadlineNs: integer|Long expected";
                    }
                    if (message.inheritedState != null && message.hasOwnProperty("inheritedState"))
                        if (!$util.isInteger(message.inheritedState) && !(message.inheritedState && $util.isInteger(message.inheritedState.low) && $util.isInteger(message.inheritedState.high)))
                            return "inheritedState: integer|Long expected";
                    if (message.hostEnvironment != null && message.hasOwnProperty("hostEnvironment"))
                        if (!$util.isInteger(message.hostEnvironment) && !(message.hostEnvironment && $util.isInteger(message.hostEnvironment.low) && $util.isInteger(message.hostEnvironment.high)))
                            return "hostEnvironment: integer|Long expected";
                    return null;
                };

                InvocationOptions.fromObject = function fromObject(object, long) {
                    if (object instanceof $root.baml_bridge.cffi.v1.InvocationOptions)
                        return object;
                    if (!$util.isObject(object))
                        throw TypeError(".baml_bridge.cffi.v1.InvocationOptions: object expected");
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let message = new $root.baml_bridge.cffi.v1.InvocationOptions();
                    if (object.trace != null) {
                        if (!$util.isObject(object.trace))
                            throw TypeError(".baml_bridge.cffi.v1.InvocationOptions.trace: object expected");
                        message.trace = $root.baml_bridge.cffi.v1.TraceSelection.fromObject(object.trace, long + 1);
                    }
                    if (object.cancel != null) {
                        if (!$util.isObject(object.cancel))
                            throw TypeError(".baml_bridge.cffi.v1.InvocationOptions.cancel: object expected");
                        message.cancel = $root.baml_bridge.cffi.v1.InboundValue.fromObject(object.cancel, long + 1);
                    }
                    if (object.deadlineNs != null)
                        if ($util.Long)
                            message.deadlineNs = $util.Long.fromValue(object.deadlineNs, true);
                        else if (typeof object.deadlineNs === "string")
                            message.deadlineNs = parseInt(object.deadlineNs, 10);
                        else if (typeof object.deadlineNs === "number")
                            message.deadlineNs = object.deadlineNs;
                        else if (typeof object.deadlineNs === "object")
                            message.deadlineNs = new $util.LongBits(object.deadlineNs.low >>> 0, object.deadlineNs.high >>> 0).toNumber(true);
                    if (object.inheritedState != null)
                        if ($util.Long)
                            message.inheritedState = $util.Long.fromValue(object.inheritedState, true);
                        else if (typeof object.inheritedState === "string")
                            message.inheritedState = parseInt(object.inheritedState, 10);
                        else if (typeof object.inheritedState === "number")
                            message.inheritedState = object.inheritedState;
                        else if (typeof object.inheritedState === "object")
                            message.inheritedState = new $util.LongBits(object.inheritedState.low >>> 0, object.inheritedState.high >>> 0).toNumber(true);
                    if (object.hostEnvironment != null)
                        if ($util.Long)
                            message.hostEnvironment = $util.Long.fromValue(object.hostEnvironment, true);
                        else if (typeof object.hostEnvironment === "string")
                            message.hostEnvironment = parseInt(object.hostEnvironment, 10);
                        else if (typeof object.hostEnvironment === "number")
                            message.hostEnvironment = object.hostEnvironment;
                        else if (typeof object.hostEnvironment === "object")
                            message.hostEnvironment = new $util.LongBits(object.hostEnvironment.low >>> 0, object.hostEnvironment.high >>> 0).toNumber(true);
                    return message;
                };

                InvocationOptions.toObject = function toObject(message, options, q) {
                    if (!options)
                        options = {};
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    let object = {};
                    if (options.defaults) {
                        object.trace = null;
                        object.cancel = null;
                        if ($util.Long) {
                            let long = new $util.Long(0, 0, true);
                            object.inheritedState = options.longs === String ? long.toString() : options.longs === Number ? long.toNumber() : typeof BigInt !== "undefined" && options.longs === BigInt ? long.toBigInt() : long;
                        } else
                            object.inheritedState = options.longs === String ? "0" : typeof BigInt !== "undefined" && options.longs === BigInt ? BigInt("0") : 0;
                        if ($util.Long) {
                            let long = new $util.Long(0, 0, true);
                            object.hostEnvironment = options.longs === String ? long.toString() : options.longs === Number ? long.toNumber() : typeof BigInt !== "undefined" && options.longs === BigInt ? long.toBigInt() : long;
                        } else
                            object.hostEnvironment = options.longs === String ? "0" : typeof BigInt !== "undefined" && options.longs === BigInt ? BigInt("0") : 0;
                    }
                    if (message.trace != null && message.hasOwnProperty("trace"))
                        object.trace = $root.baml_bridge.cffi.v1.TraceSelection.toObject(message.trace, options, q + 1);
                    if (message.cancel != null && message.hasOwnProperty("cancel"))
                        object.cancel = $root.baml_bridge.cffi.v1.InboundValue.toObject(message.cancel, options, q + 1);
                    if (message.deadlineNs != null && message.hasOwnProperty("deadlineNs")) {
                        if (typeof BigInt !== "undefined" && options.longs === BigInt)
                            object.deadlineNs = typeof message.deadlineNs === "number" ? BigInt(message.deadlineNs) : $util.Long.fromBits(message.deadlineNs.low >>> 0, message.deadlineNs.high >>> 0, true).toBigInt();
                        else if (typeof message.deadlineNs === "number")
                            object.deadlineNs = options.longs === String ? String(message.deadlineNs) : message.deadlineNs;
                        else
                            object.deadlineNs = options.longs === String ? $util.Long.prototype.toString.call(message.deadlineNs) : options.longs === Number ? new $util.LongBits(message.deadlineNs.low >>> 0, message.deadlineNs.high >>> 0).toNumber(true) : message.deadlineNs;
                        if (options.oneofs)
                            object._deadlineNs = "deadlineNs";
                    }
                    if (message.inheritedState != null && message.hasOwnProperty("inheritedState"))
                        if (typeof BigInt !== "undefined" && options.longs === BigInt)
                            object.inheritedState = typeof message.inheritedState === "number" ? BigInt(message.inheritedState) : $util.Long.fromBits(message.inheritedState.low >>> 0, message.inheritedState.high >>> 0, true).toBigInt();
                        else if (typeof message.inheritedState === "number")
                            object.inheritedState = options.longs === String ? String(message.inheritedState) : message.inheritedState;
                        else
                            object.inheritedState = options.longs === String ? $util.Long.prototype.toString.call(message.inheritedState) : options.longs === Number ? new $util.LongBits(message.inheritedState.low >>> 0, message.inheritedState.high >>> 0).toNumber(true) : message.inheritedState;
                    if (message.hostEnvironment != null && message.hasOwnProperty("hostEnvironment"))
                        if (typeof BigInt !== "undefined" && options.longs === BigInt)
                            object.hostEnvironment = typeof message.hostEnvironment === "number" ? BigInt(message.hostEnvironment) : $util.Long.fromBits(message.hostEnvironment.low >>> 0, message.hostEnvironment.high >>> 0, true).toBigInt();
                        else if (typeof message.hostEnvironment === "number")
                            object.hostEnvironment = options.longs === String ? String(message.hostEnvironment) : message.hostEnvironment;
                        else
                            object.hostEnvironment = options.longs === String ? $util.Long.prototype.toString.call(message.hostEnvironment) : options.longs === Number ? new $util.LongBits(message.hostEnvironment.low >>> 0, message.hostEnvironment.high >>> 0).toNumber(true) : message.hostEnvironment;
                    return object;
                };

                InvocationOptions.prototype.toJSON = function toJSON() {
                    return this.constructor.toObject(this, $protobuf.util.toJSONOptions);
                };

                InvocationOptions.getTypeUrl = function getTypeUrl(typeUrlPrefix) {
                    if (typeUrlPrefix === undefined) {
                        typeUrlPrefix = "type.googleapis.com";
                    }
                    return typeUrlPrefix + "/baml_bridge.cffi.v1.InvocationOptions";
                };

                return InvocationOptions;
            })();

            v1.TraceSelection = (function() {

                function TraceSelection(properties) {
                    if (properties)
                        for (let keys = Object.keys(properties), i = 0; i < keys.length; ++i)
                            if (properties[keys[i]] != null && keys[i] !== "__proto__")
                                this[keys[i]] = properties[keys[i]];
                }

                TraceSelection.prototype.options = null;

                TraceSelection.prototype.reservation = null;

                let $oneOfFields;

                Object.defineProperty(TraceSelection.prototype, "selection", {
                    get: $util.oneOfGetter($oneOfFields = ["options", "reservation"]),
                    set: $util.oneOfSetter($oneOfFields)
                });

                TraceSelection.create = function create(properties) {
                    return new TraceSelection(properties);
                };

                TraceSelection.encode = function encode(message, writer, q) {
                    if (!writer)
                        writer = $Writer.create();
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    if (message.options != null && Object.hasOwnProperty.call(message, "options"))
                        $root.baml_bridge.cffi.v1.TraceOptions.encode(message.options, writer.uint32(10).fork(), q + 1).ldelim();
                    if (message.reservation != null && Object.hasOwnProperty.call(message, "reservation"))
                        writer.uint32(16).uint64(message.reservation);
                    return writer;
                };

                TraceSelection.encodeDelimited = function encodeDelimited(message, writer) {
                    return this.encode(message, writer && writer.len ? writer.fork() : writer).ldelim();
                };

                TraceSelection.decode = function decode(reader, length, error, long) {
                    if (!(reader instanceof $Reader))
                        reader = $Reader.create(reader);
                    if (long === undefined)
                        long = 0;
                    if (long > $Reader.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let end = length === undefined ? reader.len : reader.pos + length, message = new $root.baml_bridge.cffi.v1.TraceSelection();
                    while (reader.pos < end) {
                        let tag = reader.uint32();
                        if (tag === error)
                            break;
                        switch (tag >>> 3) {
                        case 1: {
                                message.options = $root.baml_bridge.cffi.v1.TraceOptions.decode(reader, reader.uint32(), undefined, long + 1);
                                break;
                            }
                        case 2: {
                                message.reservation = reader.uint64();
                                break;
                            }
                        default:
                            reader.skipType(tag & 7, long);
                            break;
                        }
                    }
                    return message;
                };

                TraceSelection.decodeDelimited = function decodeDelimited(reader) {
                    if (!(reader instanceof $Reader))
                        reader = new $Reader(reader);
                    return this.decode(reader, reader.uint32());
                };

                TraceSelection.verify = function verify(message, long) {
                    if (typeof message !== "object" || message === null)
                        return "object expected";
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        return "maximum nesting depth exceeded";
                    let properties = {};
                    if (message.options != null && message.hasOwnProperty("options")) {
                        properties.selection = 1;
                        {
                            let error = $root.baml_bridge.cffi.v1.TraceOptions.verify(message.options, long + 1);
                            if (error)
                                return "options." + error;
                        }
                    }
                    if (message.reservation != null && message.hasOwnProperty("reservation")) {
                        if (properties.selection === 1)
                            return "selection: multiple values";
                        properties.selection = 1;
                        if (!$util.isInteger(message.reservation) && !(message.reservation && $util.isInteger(message.reservation.low) && $util.isInteger(message.reservation.high)))
                            return "reservation: integer|Long expected";
                    }
                    return null;
                };

                TraceSelection.fromObject = function fromObject(object, long) {
                    if (object instanceof $root.baml_bridge.cffi.v1.TraceSelection)
                        return object;
                    if (!$util.isObject(object))
                        throw TypeError(".baml_bridge.cffi.v1.TraceSelection: object expected");
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let message = new $root.baml_bridge.cffi.v1.TraceSelection();
                    if (object.options != null) {
                        if (!$util.isObject(object.options))
                            throw TypeError(".baml_bridge.cffi.v1.TraceSelection.options: object expected");
                        message.options = $root.baml_bridge.cffi.v1.TraceOptions.fromObject(object.options, long + 1);
                    }
                    if (object.reservation != null)
                        if ($util.Long)
                            message.reservation = $util.Long.fromValue(object.reservation, true);
                        else if (typeof object.reservation === "string")
                            message.reservation = parseInt(object.reservation, 10);
                        else if (typeof object.reservation === "number")
                            message.reservation = object.reservation;
                        else if (typeof object.reservation === "object")
                            message.reservation = new $util.LongBits(object.reservation.low >>> 0, object.reservation.high >>> 0).toNumber(true);
                    return message;
                };

                TraceSelection.toObject = function toObject(message, options, q) {
                    if (!options)
                        options = {};
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    let object = {};
                    if (message.options != null && message.hasOwnProperty("options")) {
                        object.options = $root.baml_bridge.cffi.v1.TraceOptions.toObject(message.options, options, q + 1);
                        if (options.oneofs)
                            object.selection = "options";
                    }
                    if (message.reservation != null && message.hasOwnProperty("reservation")) {
                        if (typeof BigInt !== "undefined" && options.longs === BigInt)
                            object.reservation = typeof message.reservation === "number" ? BigInt(message.reservation) : $util.Long.fromBits(message.reservation.low >>> 0, message.reservation.high >>> 0, true).toBigInt();
                        else if (typeof message.reservation === "number")
                            object.reservation = options.longs === String ? String(message.reservation) : message.reservation;
                        else
                            object.reservation = options.longs === String ? $util.Long.prototype.toString.call(message.reservation) : options.longs === Number ? new $util.LongBits(message.reservation.low >>> 0, message.reservation.high >>> 0).toNumber(true) : message.reservation;
                        if (options.oneofs)
                            object.selection = "reservation";
                    }
                    return object;
                };

                TraceSelection.prototype.toJSON = function toJSON() {
                    return this.constructor.toObject(this, $protobuf.util.toJSONOptions);
                };

                TraceSelection.getTypeUrl = function getTypeUrl(typeUrlPrefix) {
                    if (typeUrlPrefix === undefined) {
                        typeUrlPrefix = "type.googleapis.com";
                    }
                    return typeUrlPrefix + "/baml_bridge.cffi.v1.TraceSelection";
                };

                return TraceSelection;
            })();

            v1.TraceOptions = (function() {

                function TraceOptions(properties) {
                    this.metadata = {};
                    if (properties)
                        for (let keys = Object.keys(properties), i = 0; i < keys.length; ++i)
                            if (properties[keys[i]] != null && keys[i] !== "__proto__")
                                this[keys[i]] = properties[keys[i]];
                }

                TraceOptions.prototype.mode = null;

                TraceOptions.prototype.inputs = null;

                TraceOptions.prototype.output = null;

                TraceOptions.prototype.error = null;

                TraceOptions.prototype.distinctId = null;

                TraceOptions.prototype.metadata = $util.emptyObject;

                let $oneOfFields;

                Object.defineProperty(TraceOptions.prototype, "_mode", {
                    get: $util.oneOfGetter($oneOfFields = ["mode"]),
                    set: $util.oneOfSetter($oneOfFields)
                });

                Object.defineProperty(TraceOptions.prototype, "_inputs", {
                    get: $util.oneOfGetter($oneOfFields = ["inputs"]),
                    set: $util.oneOfSetter($oneOfFields)
                });

                Object.defineProperty(TraceOptions.prototype, "_output", {
                    get: $util.oneOfGetter($oneOfFields = ["output"]),
                    set: $util.oneOfSetter($oneOfFields)
                });

                Object.defineProperty(TraceOptions.prototype, "_error", {
                    get: $util.oneOfGetter($oneOfFields = ["error"]),
                    set: $util.oneOfSetter($oneOfFields)
                });

                Object.defineProperty(TraceOptions.prototype, "_distinctId", {
                    get: $util.oneOfGetter($oneOfFields = ["distinctId"]),
                    set: $util.oneOfSetter($oneOfFields)
                });

                TraceOptions.create = function create(properties) {
                    return new TraceOptions(properties);
                };

                TraceOptions.encode = function encode(message, writer, q) {
                    if (!writer)
                        writer = $Writer.create();
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    if (message.mode != null && Object.hasOwnProperty.call(message, "mode"))
                        writer.uint32(8).int32(message.mode);
                    if (message.inputs != null && Object.hasOwnProperty.call(message, "inputs"))
                        writer.uint32(16).bool(message.inputs);
                    if (message.output != null && Object.hasOwnProperty.call(message, "output"))
                        writer.uint32(24).bool(message.output);
                    if (message.error != null && Object.hasOwnProperty.call(message, "error"))
                        writer.uint32(32).bool(message.error);
                    if (message.distinctId != null && Object.hasOwnProperty.call(message, "distinctId"))
                        writer.uint32(42).string(message.distinctId);
                    if (message.metadata != null && Object.hasOwnProperty.call(message, "metadata"))
                        for (let keys = Object.keys(message.metadata), i = 0; i < keys.length; ++i) {
                            writer.uint32(50).fork().uint32(10).string(keys[i]);
                            $root.baml_bridge.cffi.v1.TraceMetadataValue.encode(message.metadata[keys[i]], writer.uint32(18).fork(), q + 1).ldelim().ldelim();
                        }
                    return writer;
                };

                TraceOptions.encodeDelimited = function encodeDelimited(message, writer) {
                    return this.encode(message, writer && writer.len ? writer.fork() : writer).ldelim();
                };

                TraceOptions.decode = function decode(reader, length, error, long) {
                    if (!(reader instanceof $Reader))
                        reader = $Reader.create(reader);
                    if (long === undefined)
                        long = 0;
                    if (long > $Reader.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let end = length === undefined ? reader.len : reader.pos + length, message = new $root.baml_bridge.cffi.v1.TraceOptions(), key, value;
                    while (reader.pos < end) {
                        let tag = reader.uint32();
                        if (tag === error)
                            break;
                        switch (tag >>> 3) {
                        case 1: {
                                message.mode = reader.int32();
                                break;
                            }
                        case 2: {
                                message.inputs = reader.bool();
                                break;
                            }
                        case 3: {
                                message.output = reader.bool();
                                break;
                            }
                        case 4: {
                                message.error = reader.bool();
                                break;
                            }
                        case 5: {
                                message.distinctId = reader.string();
                                break;
                            }
                        case 6: {
                                if (message.metadata === $util.emptyObject)
                                    message.metadata = {};
                                let end2 = reader.uint32() + reader.pos;
                                key = "";
                                value = null;
                                while (reader.pos < end2) {
                                    let tag2 = reader.uint32();
                                    switch (tag2 >>> 3) {
                                    case 1:
                                        key = reader.string();
                                        break;
                                    case 2:
                                        value = $root.baml_bridge.cffi.v1.TraceMetadataValue.decode(reader, reader.uint32(), undefined, long + 1);
                                        break;
                                    default:
                                        reader.skipType(tag2 & 7, long);
                                        break;
                                    }
                                }
                                if (key === "__proto__")
                                    $util.makeProp(message.metadata, key);
                                message.metadata[key] = value;
                                break;
                            }
                        default:
                            reader.skipType(tag & 7, long);
                            break;
                        }
                    }
                    return message;
                };

                TraceOptions.decodeDelimited = function decodeDelimited(reader) {
                    if (!(reader instanceof $Reader))
                        reader = new $Reader(reader);
                    return this.decode(reader, reader.uint32());
                };

                TraceOptions.verify = function verify(message, long) {
                    if (typeof message !== "object" || message === null)
                        return "object expected";
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        return "maximum nesting depth exceeded";
                    let properties = {};
                    if (message.mode != null && message.hasOwnProperty("mode")) {
                        properties._mode = 1;
                        switch (message.mode) {
                        default:
                            return "mode: enum value expected";
                        case 0:
                        case 1:
                        case 2:
                        case 3:
                            break;
                        }
                    }
                    if (message.inputs != null && message.hasOwnProperty("inputs")) {
                        properties._inputs = 1;
                        if (typeof message.inputs !== "boolean")
                            return "inputs: boolean expected";
                    }
                    if (message.output != null && message.hasOwnProperty("output")) {
                        properties._output = 1;
                        if (typeof message.output !== "boolean")
                            return "output: boolean expected";
                    }
                    if (message.error != null && message.hasOwnProperty("error")) {
                        properties._error = 1;
                        if (typeof message.error !== "boolean")
                            return "error: boolean expected";
                    }
                    if (message.distinctId != null && message.hasOwnProperty("distinctId")) {
                        properties._distinctId = 1;
                        if (!$util.isString(message.distinctId))
                            return "distinctId: string expected";
                    }
                    if (message.metadata != null && message.hasOwnProperty("metadata")) {
                        if (!$util.isObject(message.metadata))
                            return "metadata: object expected";
                        let key = Object.keys(message.metadata);
                        for (let i = 0; i < key.length; ++i) {
                            let error = $root.baml_bridge.cffi.v1.TraceMetadataValue.verify(message.metadata[key[i]], long + 1);
                            if (error)
                                return "metadata." + error;
                        }
                    }
                    return null;
                };

                TraceOptions.fromObject = function fromObject(object, long) {
                    if (object instanceof $root.baml_bridge.cffi.v1.TraceOptions)
                        return object;
                    if (!$util.isObject(object))
                        throw TypeError(".baml_bridge.cffi.v1.TraceOptions: object expected");
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let message = new $root.baml_bridge.cffi.v1.TraceOptions();
                    switch (object.mode) {
                    default:
                        if (typeof object.mode === "number") {
                            message.mode = object.mode;
                            break;
                        }
                        break;
                    case "TRACE_MODE_UNSPECIFIED":
                    case 0:
                        message.mode = 0;
                        break;
                    case "TRACE_MODE_HIDDEN":
                    case 1:
                        message.mode = 1;
                        break;
                    case "TRACE_MODE_TIMING":
                    case 2:
                        message.mode = 2;
                        break;
                    case "TRACE_MODE_SPAN":
                    case 3:
                        message.mode = 3;
                        break;
                    }
                    if (object.inputs != null)
                        message.inputs = Boolean(object.inputs);
                    if (object.output != null)
                        message.output = Boolean(object.output);
                    if (object.error != null)
                        message.error = Boolean(object.error);
                    if (object.distinctId != null)
                        message.distinctId = String(object.distinctId);
                    if (object.metadata) {
                        if (!$util.isObject(object.metadata))
                            throw TypeError(".baml_bridge.cffi.v1.TraceOptions.metadata: object expected");
                        message.metadata = {};
                        for (let keys = Object.keys(object.metadata), i = 0; i < keys.length; ++i) {
                            if (keys[i] === "__proto__")
                                $util.makeProp(message.metadata, keys[i]);
                            if (!$util.isObject(object.metadata[keys[i]]))
                                throw TypeError(".baml_bridge.cffi.v1.TraceOptions.metadata: object expected");
                            message.metadata[keys[i]] = $root.baml_bridge.cffi.v1.TraceMetadataValue.fromObject(object.metadata[keys[i]], long + 1);
                        }
                    }
                    return message;
                };

                TraceOptions.toObject = function toObject(message, options, q) {
                    if (!options)
                        options = {};
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    let object = {};
                    if (options.objects || options.defaults)
                        object.metadata = {};
                    if (message.mode != null && message.hasOwnProperty("mode")) {
                        object.mode = options.enums === String ? $root.baml_bridge.cffi.v1.TraceMode[message.mode] === undefined ? message.mode : $root.baml_bridge.cffi.v1.TraceMode[message.mode] : message.mode;
                        if (options.oneofs)
                            object._mode = "mode";
                    }
                    if (message.inputs != null && message.hasOwnProperty("inputs")) {
                        object.inputs = message.inputs;
                        if (options.oneofs)
                            object._inputs = "inputs";
                    }
                    if (message.output != null && message.hasOwnProperty("output")) {
                        object.output = message.output;
                        if (options.oneofs)
                            object._output = "output";
                    }
                    if (message.error != null && message.hasOwnProperty("error")) {
                        object.error = message.error;
                        if (options.oneofs)
                            object._error = "error";
                    }
                    if (message.distinctId != null && message.hasOwnProperty("distinctId")) {
                        object.distinctId = message.distinctId;
                        if (options.oneofs)
                            object._distinctId = "distinctId";
                    }
                    let keys2;
                    if (message.metadata && (keys2 = Object.keys(message.metadata)).length) {
                        object.metadata = {};
                        for (let j = 0; j < keys2.length; ++j) {
                            if (keys2[j] === "__proto__")
                                $util.makeProp(object.metadata, keys2[j]);
                            object.metadata[keys2[j]] = $root.baml_bridge.cffi.v1.TraceMetadataValue.toObject(message.metadata[keys2[j]], options, q + 1);
                        }
                    }
                    return object;
                };

                TraceOptions.prototype.toJSON = function toJSON() {
                    return this.constructor.toObject(this, $protobuf.util.toJSONOptions);
                };

                TraceOptions.getTypeUrl = function getTypeUrl(typeUrlPrefix) {
                    if (typeUrlPrefix === undefined) {
                        typeUrlPrefix = "type.googleapis.com";
                    }
                    return typeUrlPrefix + "/baml_bridge.cffi.v1.TraceOptions";
                };

                return TraceOptions;
            })();

            v1.TraceMode = (function() {
                const valuesById = {}, values = Object.create(valuesById);
                values[valuesById[0] = "TRACE_MODE_UNSPECIFIED"] = 0;
                values[valuesById[1] = "TRACE_MODE_HIDDEN"] = 1;
                values[valuesById[2] = "TRACE_MODE_TIMING"] = 2;
                values[valuesById[3] = "TRACE_MODE_SPAN"] = 3;
                return values;
            })();

            v1.TraceMetadataValue = (function() {

                function TraceMetadataValue(properties) {
                    if (properties)
                        for (let keys = Object.keys(properties), i = 0; i < keys.length; ++i)
                            if (properties[keys[i]] != null && keys[i] !== "__proto__")
                                this[keys[i]] = properties[keys[i]];
                }

                TraceMetadataValue.prototype.stringValue = null;

                TraceMetadataValue.prototype.intValue = null;

                TraceMetadataValue.prototype.floatValue = null;

                TraceMetadataValue.prototype.boolValue = null;

                TraceMetadataValue.prototype.remove = null;

                let $oneOfFields;

                Object.defineProperty(TraceMetadataValue.prototype, "value", {
                    get: $util.oneOfGetter($oneOfFields = ["stringValue", "intValue", "floatValue", "boolValue", "remove"]),
                    set: $util.oneOfSetter($oneOfFields)
                });

                TraceMetadataValue.create = function create(properties) {
                    return new TraceMetadataValue(properties);
                };

                TraceMetadataValue.encode = function encode(message, writer, q) {
                    if (!writer)
                        writer = $Writer.create();
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    if (message.stringValue != null && Object.hasOwnProperty.call(message, "stringValue"))
                        writer.uint32(10).string(message.stringValue);
                    if (message.intValue != null && Object.hasOwnProperty.call(message, "intValue"))
                        writer.uint32(16).sint64(message.intValue);
                    if (message.floatValue != null && Object.hasOwnProperty.call(message, "floatValue"))
                        writer.uint32(25).double(message.floatValue);
                    if (message.boolValue != null && Object.hasOwnProperty.call(message, "boolValue"))
                        writer.uint32(32).bool(message.boolValue);
                    if (message.remove != null && Object.hasOwnProperty.call(message, "remove"))
                        writer.uint32(40).bool(message.remove);
                    return writer;
                };

                TraceMetadataValue.encodeDelimited = function encodeDelimited(message, writer) {
                    return this.encode(message, writer && writer.len ? writer.fork() : writer).ldelim();
                };

                TraceMetadataValue.decode = function decode(reader, length, error, long) {
                    if (!(reader instanceof $Reader))
                        reader = $Reader.create(reader);
                    if (long === undefined)
                        long = 0;
                    if (long > $Reader.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let end = length === undefined ? reader.len : reader.pos + length, message = new $root.baml_bridge.cffi.v1.TraceMetadataValue();
                    while (reader.pos < end) {
                        let tag = reader.uint32();
                        if (tag === error)
                            break;
                        switch (tag >>> 3) {
                        case 1: {
                                message.stringValue = reader.string();
                                break;
                            }
                        case 2: {
                                message.intValue = reader.sint64();
                                break;
                            }
                        case 3: {
                                message.floatValue = reader.double();
                                break;
                            }
                        case 4: {
                                message.boolValue = reader.bool();
                                break;
                            }
                        case 5: {
                                message.remove = reader.bool();
                                break;
                            }
                        default:
                            reader.skipType(tag & 7, long);
                            break;
                        }
                    }
                    return message;
                };

                TraceMetadataValue.decodeDelimited = function decodeDelimited(reader) {
                    if (!(reader instanceof $Reader))
                        reader = new $Reader(reader);
                    return this.decode(reader, reader.uint32());
                };

                TraceMetadataValue.verify = function verify(message, long) {
                    if (typeof message !== "object" || message === null)
                        return "object expected";
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        return "maximum nesting depth exceeded";
                    let properties = {};
                    if (message.stringValue != null && message.hasOwnProperty("stringValue")) {
                        properties.value = 1;
                        if (!$util.isString(message.stringValue))
                            return "stringValue: string expected";
                    }
                    if (message.intValue != null && message.hasOwnProperty("intValue")) {
                        if (properties.value === 1)
                            return "value: multiple values";
                        properties.value = 1;
                        if (!$util.isInteger(message.intValue) && !(message.intValue && $util.isInteger(message.intValue.low) && $util.isInteger(message.intValue.high)))
                            return "intValue: integer|Long expected";
                    }
                    if (message.floatValue != null && message.hasOwnProperty("floatValue")) {
                        if (properties.value === 1)
                            return "value: multiple values";
                        properties.value = 1;
                        if (typeof message.floatValue !== "number")
                            return "floatValue: number expected";
                    }
                    if (message.boolValue != null && message.hasOwnProperty("boolValue")) {
                        if (properties.value === 1)
                            return "value: multiple values";
                        properties.value = 1;
                        if (typeof message.boolValue !== "boolean")
                            return "boolValue: boolean expected";
                    }
                    if (message.remove != null && message.hasOwnProperty("remove")) {
                        if (properties.value === 1)
                            return "value: multiple values";
                        properties.value = 1;
                        if (typeof message.remove !== "boolean")
                            return "remove: boolean expected";
                    }
                    return null;
                };

                TraceMetadataValue.fromObject = function fromObject(object, long) {
                    if (object instanceof $root.baml_bridge.cffi.v1.TraceMetadataValue)
                        return object;
                    if (!$util.isObject(object))
                        throw TypeError(".baml_bridge.cffi.v1.TraceMetadataValue: object expected");
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let message = new $root.baml_bridge.cffi.v1.TraceMetadataValue();
                    if (object.stringValue != null)
                        message.stringValue = String(object.stringValue);
                    if (object.intValue != null)
                        if ($util.Long)
                            message.intValue = $util.Long.fromValue(object.intValue, false);
                        else if (typeof object.intValue === "string")
                            message.intValue = parseInt(object.intValue, 10);
                        else if (typeof object.intValue === "number")
                            message.intValue = object.intValue;
                        else if (typeof object.intValue === "object")
                            message.intValue = new $util.LongBits(object.intValue.low >>> 0, object.intValue.high >>> 0).toNumber();
                    if (object.floatValue != null)
                        message.floatValue = Number(object.floatValue);
                    if (object.boolValue != null)
                        message.boolValue = Boolean(object.boolValue);
                    if (object.remove != null)
                        message.remove = Boolean(object.remove);
                    return message;
                };

                TraceMetadataValue.toObject = function toObject(message, options, q) {
                    if (!options)
                        options = {};
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    let object = {};
                    if (message.stringValue != null && message.hasOwnProperty("stringValue")) {
                        object.stringValue = message.stringValue;
                        if (options.oneofs)
                            object.value = "stringValue";
                    }
                    if (message.intValue != null && message.hasOwnProperty("intValue")) {
                        if (typeof BigInt !== "undefined" && options.longs === BigInt)
                            object.intValue = typeof message.intValue === "number" ? BigInt(message.intValue) : $util.Long.fromBits(message.intValue.low >>> 0, message.intValue.high >>> 0, false).toBigInt();
                        else if (typeof message.intValue === "number")
                            object.intValue = options.longs === String ? String(message.intValue) : message.intValue;
                        else
                            object.intValue = options.longs === String ? $util.Long.prototype.toString.call(message.intValue) : options.longs === Number ? new $util.LongBits(message.intValue.low >>> 0, message.intValue.high >>> 0).toNumber() : message.intValue;
                        if (options.oneofs)
                            object.value = "intValue";
                    }
                    if (message.floatValue != null && message.hasOwnProperty("floatValue")) {
                        object.floatValue = options.json && !isFinite(message.floatValue) ? String(message.floatValue) : message.floatValue;
                        if (options.oneofs)
                            object.value = "floatValue";
                    }
                    if (message.boolValue != null && message.hasOwnProperty("boolValue")) {
                        object.boolValue = message.boolValue;
                        if (options.oneofs)
                            object.value = "boolValue";
                    }
                    if (message.remove != null && message.hasOwnProperty("remove")) {
                        object.remove = message.remove;
                        if (options.oneofs)
                            object.value = "remove";
                    }
                    return object;
                };

                TraceMetadataValue.prototype.toJSON = function toJSON() {
                    return this.constructor.toObject(this, $protobuf.util.toJSONOptions);
                };

                TraceMetadataValue.getTypeUrl = function getTypeUrl(typeUrlPrefix) {
                    if (typeUrlPrefix === undefined) {
                        typeUrlPrefix = "type.googleapis.com";
                    }
                    return typeUrlPrefix + "/baml_bridge.cffi.v1.TraceMetadataValue";
                };

                return TraceMetadataValue;
            })();

            v1.CallAck = (function() {

                function CallAck(properties) {
                    if (properties)
                        for (let keys = Object.keys(properties), i = 0; i < keys.length; ++i)
                            if (properties[keys[i]] != null && keys[i] !== "__proto__")
                                this[keys[i]] = properties[keys[i]];
                }

                CallAck.prototype.error = null;

                let $oneOfFields;

                Object.defineProperty(CallAck.prototype, "response", {
                    get: $util.oneOfGetter($oneOfFields = ["error"]),
                    set: $util.oneOfSetter($oneOfFields)
                });

                CallAck.create = function create(properties) {
                    return new CallAck(properties);
                };

                CallAck.encode = function encode(message, writer, q) {
                    if (!writer)
                        writer = $Writer.create();
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    if (message.error != null && Object.hasOwnProperty.call(message, "error"))
                        writer.uint32(10).string(message.error);
                    return writer;
                };

                CallAck.encodeDelimited = function encodeDelimited(message, writer) {
                    return this.encode(message, writer && writer.len ? writer.fork() : writer).ldelim();
                };

                CallAck.decode = function decode(reader, length, error, long) {
                    if (!(reader instanceof $Reader))
                        reader = $Reader.create(reader);
                    if (long === undefined)
                        long = 0;
                    if (long > $Reader.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let end = length === undefined ? reader.len : reader.pos + length, message = new $root.baml_bridge.cffi.v1.CallAck();
                    while (reader.pos < end) {
                        let tag = reader.uint32();
                        if (tag === error)
                            break;
                        switch (tag >>> 3) {
                        case 1: {
                                message.error = reader.string();
                                break;
                            }
                        default:
                            reader.skipType(tag & 7, long);
                            break;
                        }
                    }
                    return message;
                };

                CallAck.decodeDelimited = function decodeDelimited(reader) {
                    if (!(reader instanceof $Reader))
                        reader = new $Reader(reader);
                    return this.decode(reader, reader.uint32());
                };

                CallAck.verify = function verify(message, long) {
                    if (typeof message !== "object" || message === null)
                        return "object expected";
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        return "maximum nesting depth exceeded";
                    let properties = {};
                    if (message.error != null && message.hasOwnProperty("error")) {
                        properties.response = 1;
                        if (!$util.isString(message.error))
                            return "error: string expected";
                    }
                    return null;
                };

                CallAck.fromObject = function fromObject(object, long) {
                    if (object instanceof $root.baml_bridge.cffi.v1.CallAck)
                        return object;
                    if (!$util.isObject(object))
                        throw TypeError(".baml_bridge.cffi.v1.CallAck: object expected");
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let message = new $root.baml_bridge.cffi.v1.CallAck();
                    if (object.error != null)
                        message.error = String(object.error);
                    return message;
                };

                CallAck.toObject = function toObject(message, options, q) {
                    if (!options)
                        options = {};
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    let object = {};
                    if (message.error != null && message.hasOwnProperty("error")) {
                        object.error = message.error;
                        if (options.oneofs)
                            object.response = "error";
                    }
                    return object;
                };

                CallAck.prototype.toJSON = function toJSON() {
                    return this.constructor.toObject(this, $protobuf.util.toJSONOptions);
                };

                CallAck.getTypeUrl = function getTypeUrl(typeUrlPrefix) {
                    if (typeUrlPrefix === undefined) {
                        typeUrlPrefix = "type.googleapis.com";
                    }
                    return typeUrlPrefix + "/baml_bridge.cffi.v1.CallAck";
                };

                return CallAck;
            })();

            v1.HostCallCompletion = (function() {

                function HostCallCompletion(properties) {
                    if (properties)
                        for (let keys = Object.keys(properties), i = 0; i < keys.length; ++i)
                            if (properties[keys[i]] != null && keys[i] !== "__proto__")
                                this[keys[i]] = properties[keys[i]];
                }

                HostCallCompletion.prototype.returned = null;

                HostCallCompletion.prototype.thrown = null;

                HostCallCompletion.prototype.raised = null;

                HostCallCompletion.prototype.contractViolation = null;

                HostCallCompletion.prototype.bridgeFailure = null;

                let $oneOfFields;

                Object.defineProperty(HostCallCompletion.prototype, "outcome", {
                    get: $util.oneOfGetter($oneOfFields = ["returned", "thrown", "raised", "contractViolation", "bridgeFailure"]),
                    set: $util.oneOfSetter($oneOfFields)
                });

                HostCallCompletion.create = function create(properties) {
                    return new HostCallCompletion(properties);
                };

                HostCallCompletion.encode = function encode(message, writer, q) {
                    if (!writer)
                        writer = $Writer.create();
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    if (message.returned != null && Object.hasOwnProperty.call(message, "returned"))
                        $root.baml_bridge.cffi.v1.InboundValue.encode(message.returned, writer.uint32(10).fork(), q + 1).ldelim();
                    if (message.thrown != null && Object.hasOwnProperty.call(message, "thrown"))
                        $root.baml_bridge.cffi.v1.InboundValue.encode(message.thrown, writer.uint32(18).fork(), q + 1).ldelim();
                    if (message.raised != null && Object.hasOwnProperty.call(message, "raised"))
                        $root.baml_bridge.cffi.v1.HostException.encode(message.raised, writer.uint32(26).fork(), q + 1).ldelim();
                    if (message.contractViolation != null && Object.hasOwnProperty.call(message, "contractViolation"))
                        writer.uint32(34).string(message.contractViolation);
                    if (message.bridgeFailure != null && Object.hasOwnProperty.call(message, "bridgeFailure"))
                        writer.uint32(42).string(message.bridgeFailure);
                    return writer;
                };

                HostCallCompletion.encodeDelimited = function encodeDelimited(message, writer) {
                    return this.encode(message, writer && writer.len ? writer.fork() : writer).ldelim();
                };

                HostCallCompletion.decode = function decode(reader, length, error, long) {
                    if (!(reader instanceof $Reader))
                        reader = $Reader.create(reader);
                    if (long === undefined)
                        long = 0;
                    if (long > $Reader.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let end = length === undefined ? reader.len : reader.pos + length, message = new $root.baml_bridge.cffi.v1.HostCallCompletion();
                    while (reader.pos < end) {
                        let tag = reader.uint32();
                        if (tag === error)
                            break;
                        switch (tag >>> 3) {
                        case 1: {
                                message.returned = $root.baml_bridge.cffi.v1.InboundValue.decode(reader, reader.uint32(), undefined, long + 1);
                                break;
                            }
                        case 2: {
                                message.thrown = $root.baml_bridge.cffi.v1.InboundValue.decode(reader, reader.uint32(), undefined, long + 1);
                                break;
                            }
                        case 3: {
                                message.raised = $root.baml_bridge.cffi.v1.HostException.decode(reader, reader.uint32(), undefined, long + 1);
                                break;
                            }
                        case 4: {
                                message.contractViolation = reader.string();
                                break;
                            }
                        case 5: {
                                message.bridgeFailure = reader.string();
                                break;
                            }
                        default:
                            reader.skipType(tag & 7, long);
                            break;
                        }
                    }
                    return message;
                };

                HostCallCompletion.decodeDelimited = function decodeDelimited(reader) {
                    if (!(reader instanceof $Reader))
                        reader = new $Reader(reader);
                    return this.decode(reader, reader.uint32());
                };

                HostCallCompletion.verify = function verify(message, long) {
                    if (typeof message !== "object" || message === null)
                        return "object expected";
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        return "maximum nesting depth exceeded";
                    let properties = {};
                    if (message.returned != null && message.hasOwnProperty("returned")) {
                        properties.outcome = 1;
                        {
                            let error = $root.baml_bridge.cffi.v1.InboundValue.verify(message.returned, long + 1);
                            if (error)
                                return "returned." + error;
                        }
                    }
                    if (message.thrown != null && message.hasOwnProperty("thrown")) {
                        if (properties.outcome === 1)
                            return "outcome: multiple values";
                        properties.outcome = 1;
                        {
                            let error = $root.baml_bridge.cffi.v1.InboundValue.verify(message.thrown, long + 1);
                            if (error)
                                return "thrown." + error;
                        }
                    }
                    if (message.raised != null && message.hasOwnProperty("raised")) {
                        if (properties.outcome === 1)
                            return "outcome: multiple values";
                        properties.outcome = 1;
                        {
                            let error = $root.baml_bridge.cffi.v1.HostException.verify(message.raised, long + 1);
                            if (error)
                                return "raised." + error;
                        }
                    }
                    if (message.contractViolation != null && message.hasOwnProperty("contractViolation")) {
                        if (properties.outcome === 1)
                            return "outcome: multiple values";
                        properties.outcome = 1;
                        if (!$util.isString(message.contractViolation))
                            return "contractViolation: string expected";
                    }
                    if (message.bridgeFailure != null && message.hasOwnProperty("bridgeFailure")) {
                        if (properties.outcome === 1)
                            return "outcome: multiple values";
                        properties.outcome = 1;
                        if (!$util.isString(message.bridgeFailure))
                            return "bridgeFailure: string expected";
                    }
                    return null;
                };

                HostCallCompletion.fromObject = function fromObject(object, long) {
                    if (object instanceof $root.baml_bridge.cffi.v1.HostCallCompletion)
                        return object;
                    if (!$util.isObject(object))
                        throw TypeError(".baml_bridge.cffi.v1.HostCallCompletion: object expected");
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let message = new $root.baml_bridge.cffi.v1.HostCallCompletion();
                    if (object.returned != null) {
                        if (!$util.isObject(object.returned))
                            throw TypeError(".baml_bridge.cffi.v1.HostCallCompletion.returned: object expected");
                        message.returned = $root.baml_bridge.cffi.v1.InboundValue.fromObject(object.returned, long + 1);
                    }
                    if (object.thrown != null) {
                        if (!$util.isObject(object.thrown))
                            throw TypeError(".baml_bridge.cffi.v1.HostCallCompletion.thrown: object expected");
                        message.thrown = $root.baml_bridge.cffi.v1.InboundValue.fromObject(object.thrown, long + 1);
                    }
                    if (object.raised != null) {
                        if (!$util.isObject(object.raised))
                            throw TypeError(".baml_bridge.cffi.v1.HostCallCompletion.raised: object expected");
                        message.raised = $root.baml_bridge.cffi.v1.HostException.fromObject(object.raised, long + 1);
                    }
                    if (object.contractViolation != null)
                        message.contractViolation = String(object.contractViolation);
                    if (object.bridgeFailure != null)
                        message.bridgeFailure = String(object.bridgeFailure);
                    return message;
                };

                HostCallCompletion.toObject = function toObject(message, options, q) {
                    if (!options)
                        options = {};
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    let object = {};
                    if (message.returned != null && message.hasOwnProperty("returned")) {
                        object.returned = $root.baml_bridge.cffi.v1.InboundValue.toObject(message.returned, options, q + 1);
                        if (options.oneofs)
                            object.outcome = "returned";
                    }
                    if (message.thrown != null && message.hasOwnProperty("thrown")) {
                        object.thrown = $root.baml_bridge.cffi.v1.InboundValue.toObject(message.thrown, options, q + 1);
                        if (options.oneofs)
                            object.outcome = "thrown";
                    }
                    if (message.raised != null && message.hasOwnProperty("raised")) {
                        object.raised = $root.baml_bridge.cffi.v1.HostException.toObject(message.raised, options, q + 1);
                        if (options.oneofs)
                            object.outcome = "raised";
                    }
                    if (message.contractViolation != null && message.hasOwnProperty("contractViolation")) {
                        object.contractViolation = message.contractViolation;
                        if (options.oneofs)
                            object.outcome = "contractViolation";
                    }
                    if (message.bridgeFailure != null && message.hasOwnProperty("bridgeFailure")) {
                        object.bridgeFailure = message.bridgeFailure;
                        if (options.oneofs)
                            object.outcome = "bridgeFailure";
                    }
                    return object;
                };

                HostCallCompletion.prototype.toJSON = function toJSON() {
                    return this.constructor.toObject(this, $protobuf.util.toJSONOptions);
                };

                HostCallCompletion.getTypeUrl = function getTypeUrl(typeUrlPrefix) {
                    if (typeUrlPrefix === undefined) {
                        typeUrlPrefix = "type.googleapis.com";
                    }
                    return typeUrlPrefix + "/baml_bridge.cffi.v1.HostCallCompletion";
                };

                return HostCallCompletion;
            })();

            v1.HostException = (function() {

                function HostException(properties) {
                    if (properties)
                        for (let keys = Object.keys(properties), i = 0; i < keys.length; ++i)
                            if (properties[keys[i]] != null && keys[i] !== "__proto__")
                                this[keys[i]] = properties[keys[i]];
                }

                HostException.prototype.message = "";

                HostException.prototype.className = "";

                HostException.prototype.language = "";

                HostException.prototype.traceback = null;

                HostException.prototype.handle = $util.Long ? $util.Long.fromBits(0,0,true) : 0;

                let $oneOfFields;

                Object.defineProperty(HostException.prototype, "_traceback", {
                    get: $util.oneOfGetter($oneOfFields = ["traceback"]),
                    set: $util.oneOfSetter($oneOfFields)
                });

                HostException.create = function create(properties) {
                    return new HostException(properties);
                };

                HostException.encode = function encode(message, writer, q) {
                    if (!writer)
                        writer = $Writer.create();
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    if (message.message != null && Object.hasOwnProperty.call(message, "message"))
                        writer.uint32(10).string(message.message);
                    if (message.className != null && Object.hasOwnProperty.call(message, "className"))
                        writer.uint32(18).string(message.className);
                    if (message.language != null && Object.hasOwnProperty.call(message, "language"))
                        writer.uint32(26).string(message.language);
                    if (message.traceback != null && Object.hasOwnProperty.call(message, "traceback"))
                        writer.uint32(34).string(message.traceback);
                    if (message.handle != null && Object.hasOwnProperty.call(message, "handle"))
                        writer.uint32(40).uint64(message.handle);
                    return writer;
                };

                HostException.encodeDelimited = function encodeDelimited(message, writer) {
                    return this.encode(message, writer && writer.len ? writer.fork() : writer).ldelim();
                };

                HostException.decode = function decode(reader, length, error, long) {
                    if (!(reader instanceof $Reader))
                        reader = $Reader.create(reader);
                    if (long === undefined)
                        long = 0;
                    if (long > $Reader.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let end = length === undefined ? reader.len : reader.pos + length, message = new $root.baml_bridge.cffi.v1.HostException();
                    while (reader.pos < end) {
                        let tag = reader.uint32();
                        if (tag === error)
                            break;
                        switch (tag >>> 3) {
                        case 1: {
                                message.message = reader.string();
                                break;
                            }
                        case 2: {
                                message.className = reader.string();
                                break;
                            }
                        case 3: {
                                message.language = reader.string();
                                break;
                            }
                        case 4: {
                                message.traceback = reader.string();
                                break;
                            }
                        case 5: {
                                message.handle = reader.uint64();
                                break;
                            }
                        default:
                            reader.skipType(tag & 7, long);
                            break;
                        }
                    }
                    return message;
                };

                HostException.decodeDelimited = function decodeDelimited(reader) {
                    if (!(reader instanceof $Reader))
                        reader = new $Reader(reader);
                    return this.decode(reader, reader.uint32());
                };

                HostException.verify = function verify(message, long) {
                    if (typeof message !== "object" || message === null)
                        return "object expected";
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        return "maximum nesting depth exceeded";
                    let properties = {};
                    if (message.message != null && message.hasOwnProperty("message"))
                        if (!$util.isString(message.message))
                            return "message: string expected";
                    if (message.className != null && message.hasOwnProperty("className"))
                        if (!$util.isString(message.className))
                            return "className: string expected";
                    if (message.language != null && message.hasOwnProperty("language"))
                        if (!$util.isString(message.language))
                            return "language: string expected";
                    if (message.traceback != null && message.hasOwnProperty("traceback")) {
                        properties._traceback = 1;
                        if (!$util.isString(message.traceback))
                            return "traceback: string expected";
                    }
                    if (message.handle != null && message.hasOwnProperty("handle"))
                        if (!$util.isInteger(message.handle) && !(message.handle && $util.isInteger(message.handle.low) && $util.isInteger(message.handle.high)))
                            return "handle: integer|Long expected";
                    return null;
                };

                HostException.fromObject = function fromObject(object, long) {
                    if (object instanceof $root.baml_bridge.cffi.v1.HostException)
                        return object;
                    if (!$util.isObject(object))
                        throw TypeError(".baml_bridge.cffi.v1.HostException: object expected");
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let message = new $root.baml_bridge.cffi.v1.HostException();
                    if (object.message != null)
                        message.message = String(object.message);
                    if (object.className != null)
                        message.className = String(object.className);
                    if (object.language != null)
                        message.language = String(object.language);
                    if (object.traceback != null)
                        message.traceback = String(object.traceback);
                    if (object.handle != null)
                        if ($util.Long)
                            message.handle = $util.Long.fromValue(object.handle, true);
                        else if (typeof object.handle === "string")
                            message.handle = parseInt(object.handle, 10);
                        else if (typeof object.handle === "number")
                            message.handle = object.handle;
                        else if (typeof object.handle === "object")
                            message.handle = new $util.LongBits(object.handle.low >>> 0, object.handle.high >>> 0).toNumber(true);
                    return message;
                };

                HostException.toObject = function toObject(message, options, q) {
                    if (!options)
                        options = {};
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    let object = {};
                    if (options.defaults) {
                        object.message = "";
                        object.className = "";
                        object.language = "";
                        if ($util.Long) {
                            let long = new $util.Long(0, 0, true);
                            object.handle = options.longs === String ? long.toString() : options.longs === Number ? long.toNumber() : typeof BigInt !== "undefined" && options.longs === BigInt ? long.toBigInt() : long;
                        } else
                            object.handle = options.longs === String ? "0" : typeof BigInt !== "undefined" && options.longs === BigInt ? BigInt("0") : 0;
                    }
                    if (message.message != null && message.hasOwnProperty("message"))
                        object.message = message.message;
                    if (message.className != null && message.hasOwnProperty("className"))
                        object.className = message.className;
                    if (message.language != null && message.hasOwnProperty("language"))
                        object.language = message.language;
                    if (message.traceback != null && message.hasOwnProperty("traceback")) {
                        object.traceback = message.traceback;
                        if (options.oneofs)
                            object._traceback = "traceback";
                    }
                    if (message.handle != null && message.hasOwnProperty("handle"))
                        if (typeof BigInt !== "undefined" && options.longs === BigInt)
                            object.handle = typeof message.handle === "number" ? BigInt(message.handle) : $util.Long.fromBits(message.handle.low >>> 0, message.handle.high >>> 0, true).toBigInt();
                        else if (typeof message.handle === "number")
                            object.handle = options.longs === String ? String(message.handle) : message.handle;
                        else
                            object.handle = options.longs === String ? $util.Long.prototype.toString.call(message.handle) : options.longs === Number ? new $util.LongBits(message.handle.low >>> 0, message.handle.high >>> 0).toNumber(true) : message.handle;
                    return object;
                };

                HostException.prototype.toJSON = function toJSON() {
                    return this.constructor.toObject(this, $protobuf.util.toJSONOptions);
                };

                HostException.getTypeUrl = function getTypeUrl(typeUrlPrefix) {
                    if (typeUrlPrefix === undefined) {
                        typeUrlPrefix = "type.googleapis.com";
                    }
                    return typeUrlPrefix + "/baml_bridge.cffi.v1.HostException";
                };

                return HostException;
            })();

            v1.BamlHandleType = (function() {
                const valuesById = {}, values = Object.create(valuesById);
                values[valuesById[0] = "HANDLE_UNSPECIFIED"] = 0;
                values[valuesById[2] = "UNTAGGED_BEX_HEAP"] = 2;
                values[valuesById[5] = "FUNCTION_REF"] = 5;
                values[valuesById[6] = "ADT_MEDIA_IMAGE"] = 6;
                values[valuesById[7] = "ADT_MEDIA_AUDIO"] = 7;
                values[valuesById[8] = "ADT_MEDIA_VIDEO"] = 8;
                values[valuesById[9] = "ADT_MEDIA_PDF"] = 9;
                values[valuesById[11] = "ADT_PROMPT_AST"] = 11;
                values[valuesById[14] = "ADT_TAGGED_HEAP_HANDLE"] = 14;
                values[valuesById[15] = "HOST_VALUE_CALLABLE"] = 15;
                values[valuesById[16] = "HOST_VALUE_OPAQUE"] = 16;
                values[valuesById[17] = "ADT_FUNCTION_SPEC"] = 17;
                values[valuesById[18] = "ADT_RUNTIME_VALUE"] = 18;
                values[valuesById[19] = "INVOCATION_STATE"] = 19;
                values[valuesById[20] = "TRACE_RESERVATION"] = 20;
                values[valuesById[21] = "HOST_VALUE_PIN"] = 21;
                return values;
            })();

            v1.BamlHandle = (function() {

                function BamlHandle(properties) {
                    if (properties)
                        for (let keys = Object.keys(properties), i = 0; i < keys.length; ++i)
                            if (properties[keys[i]] != null && keys[i] !== "__proto__")
                                this[keys[i]] = properties[keys[i]];
                }

                BamlHandle.prototype.key = $util.Long ? $util.Long.fromBits(0,0,true) : 0;

                BamlHandle.prototype.handleType = 0;

                BamlHandle.create = function create(properties) {
                    return new BamlHandle(properties);
                };

                BamlHandle.encode = function encode(message, writer, q) {
                    if (!writer)
                        writer = $Writer.create();
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    if (message.key != null && Object.hasOwnProperty.call(message, "key"))
                        writer.uint32(8).uint64(message.key);
                    if (message.handleType != null && Object.hasOwnProperty.call(message, "handleType"))
                        writer.uint32(16).int32(message.handleType);
                    return writer;
                };

                BamlHandle.encodeDelimited = function encodeDelimited(message, writer) {
                    return this.encode(message, writer && writer.len ? writer.fork() : writer).ldelim();
                };

                BamlHandle.decode = function decode(reader, length, error, long) {
                    if (!(reader instanceof $Reader))
                        reader = $Reader.create(reader);
                    if (long === undefined)
                        long = 0;
                    if (long > $Reader.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let end = length === undefined ? reader.len : reader.pos + length, message = new $root.baml_bridge.cffi.v1.BamlHandle();
                    while (reader.pos < end) {
                        let tag = reader.uint32();
                        if (tag === error)
                            break;
                        switch (tag >>> 3) {
                        case 1: {
                                message.key = reader.uint64();
                                break;
                            }
                        case 2: {
                                message.handleType = reader.int32();
                                break;
                            }
                        default:
                            reader.skipType(tag & 7, long);
                            break;
                        }
                    }
                    return message;
                };

                BamlHandle.decodeDelimited = function decodeDelimited(reader) {
                    if (!(reader instanceof $Reader))
                        reader = new $Reader(reader);
                    return this.decode(reader, reader.uint32());
                };

                BamlHandle.verify = function verify(message, long) {
                    if (typeof message !== "object" || message === null)
                        return "object expected";
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        return "maximum nesting depth exceeded";
                    if (message.key != null && message.hasOwnProperty("key"))
                        if (!$util.isInteger(message.key) && !(message.key && $util.isInteger(message.key.low) && $util.isInteger(message.key.high)))
                            return "key: integer|Long expected";
                    if (message.handleType != null && message.hasOwnProperty("handleType"))
                        switch (message.handleType) {
                        default:
                            return "handleType: enum value expected";
                        case 0:
                        case 2:
                        case 5:
                        case 6:
                        case 7:
                        case 8:
                        case 9:
                        case 11:
                        case 14:
                        case 15:
                        case 16:
                        case 17:
                        case 18:
                        case 19:
                        case 20:
                        case 21:
                            break;
                        }
                    return null;
                };

                BamlHandle.fromObject = function fromObject(object, long) {
                    if (object instanceof $root.baml_bridge.cffi.v1.BamlHandle)
                        return object;
                    if (!$util.isObject(object))
                        throw TypeError(".baml_bridge.cffi.v1.BamlHandle: object expected");
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let message = new $root.baml_bridge.cffi.v1.BamlHandle();
                    if (object.key != null)
                        if ($util.Long)
                            message.key = $util.Long.fromValue(object.key, true);
                        else if (typeof object.key === "string")
                            message.key = parseInt(object.key, 10);
                        else if (typeof object.key === "number")
                            message.key = object.key;
                        else if (typeof object.key === "object")
                            message.key = new $util.LongBits(object.key.low >>> 0, object.key.high >>> 0).toNumber(true);
                    switch (object.handleType) {
                    default:
                        if (typeof object.handleType === "number") {
                            message.handleType = object.handleType;
                            break;
                        }
                        break;
                    case "HANDLE_UNSPECIFIED":
                    case 0:
                        message.handleType = 0;
                        break;
                    case "UNTAGGED_BEX_HEAP":
                    case 2:
                        message.handleType = 2;
                        break;
                    case "FUNCTION_REF":
                    case 5:
                        message.handleType = 5;
                        break;
                    case "ADT_MEDIA_IMAGE":
                    case 6:
                        message.handleType = 6;
                        break;
                    case "ADT_MEDIA_AUDIO":
                    case 7:
                        message.handleType = 7;
                        break;
                    case "ADT_MEDIA_VIDEO":
                    case 8:
                        message.handleType = 8;
                        break;
                    case "ADT_MEDIA_PDF":
                    case 9:
                        message.handleType = 9;
                        break;
                    case "ADT_PROMPT_AST":
                    case 11:
                        message.handleType = 11;
                        break;
                    case "ADT_TAGGED_HEAP_HANDLE":
                    case 14:
                        message.handleType = 14;
                        break;
                    case "HOST_VALUE_CALLABLE":
                    case 15:
                        message.handleType = 15;
                        break;
                    case "HOST_VALUE_OPAQUE":
                    case 16:
                        message.handleType = 16;
                        break;
                    case "ADT_FUNCTION_SPEC":
                    case 17:
                        message.handleType = 17;
                        break;
                    case "ADT_RUNTIME_VALUE":
                    case 18:
                        message.handleType = 18;
                        break;
                    case "INVOCATION_STATE":
                    case 19:
                        message.handleType = 19;
                        break;
                    case "TRACE_RESERVATION":
                    case 20:
                        message.handleType = 20;
                        break;
                    case "HOST_VALUE_PIN":
                    case 21:
                        message.handleType = 21;
                        break;
                    }
                    return message;
                };

                BamlHandle.toObject = function toObject(message, options, q) {
                    if (!options)
                        options = {};
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    let object = {};
                    if (options.defaults) {
                        if ($util.Long) {
                            let long = new $util.Long(0, 0, true);
                            object.key = options.longs === String ? long.toString() : options.longs === Number ? long.toNumber() : typeof BigInt !== "undefined" && options.longs === BigInt ? long.toBigInt() : long;
                        } else
                            object.key = options.longs === String ? "0" : typeof BigInt !== "undefined" && options.longs === BigInt ? BigInt("0") : 0;
                        object.handleType = options.enums === String ? "HANDLE_UNSPECIFIED" : 0;
                    }
                    if (message.key != null && message.hasOwnProperty("key"))
                        if (typeof BigInt !== "undefined" && options.longs === BigInt)
                            object.key = typeof message.key === "number" ? BigInt(message.key) : $util.Long.fromBits(message.key.low >>> 0, message.key.high >>> 0, true).toBigInt();
                        else if (typeof message.key === "number")
                            object.key = options.longs === String ? String(message.key) : message.key;
                        else
                            object.key = options.longs === String ? $util.Long.prototype.toString.call(message.key) : options.longs === Number ? new $util.LongBits(message.key.low >>> 0, message.key.high >>> 0).toNumber(true) : message.key;
                    if (message.handleType != null && message.hasOwnProperty("handleType"))
                        object.handleType = options.enums === String ? $root.baml_bridge.cffi.v1.BamlHandleType[message.handleType] === undefined ? message.handleType : $root.baml_bridge.cffi.v1.BamlHandleType[message.handleType] : message.handleType;
                    return object;
                };

                BamlHandle.prototype.toJSON = function toJSON() {
                    return this.constructor.toObject(this, $protobuf.util.toJSONOptions);
                };

                BamlHandle.getTypeUrl = function getTypeUrl(typeUrlPrefix) {
                    if (typeUrlPrefix === undefined) {
                        typeUrlPrefix = "type.googleapis.com";
                    }
                    return typeUrlPrefix + "/baml_bridge.cffi.v1.BamlHandle";
                };

                return BamlHandle;
            })();

            v1.BamlTy = (function() {

                function BamlTy(properties) {
                    if (properties)
                        for (let keys = Object.keys(properties), i = 0; i < keys.length; ++i)
                            if (properties[keys[i]] != null && keys[i] !== "__proto__")
                                this[keys[i]] = properties[keys[i]];
                }

                BamlTy.prototype.primitive = null;

                BamlTy.prototype.classTy = null;

                BamlTy.prototype["enum"] = null;

                BamlTy.prototype.list = null;

                BamlTy.prototype.map = null;

                BamlTy.prototype.optional = null;

                BamlTy.prototype.union = null;

                BamlTy.prototype.literal = null;

                BamlTy.prototype.typeAlias = null;

                BamlTy.prototype.unknown = null;

                BamlTy.prototype.media = null;

                BamlTy.prototype["interface"] = null;

                BamlTy.prototype.enumVariant = null;

                BamlTy.prototype["function"] = null;

                BamlTy.prototype.future = null;

                BamlTy.prototype.metaType = null;

                BamlTy.prototype.resource = null;

                BamlTy.prototype.promptAst = null;

                BamlTy.prototype.typeVar = null;

                BamlTy.prototype.associatedTypeProjection = null;

                BamlTy.prototype.never = null;

                BamlTy.prototype.tuple = null;

                let $oneOfFields;

                Object.defineProperty(BamlTy.prototype, "ty", {
                    get: $util.oneOfGetter($oneOfFields = ["primitive", "classTy", "enum", "list", "map", "optional", "union", "literal", "typeAlias", "unknown", "media", "interface", "enumVariant", "function", "future", "metaType", "resource", "promptAst", "typeVar", "associatedTypeProjection", "never", "tuple"]),
                    set: $util.oneOfSetter($oneOfFields)
                });

                BamlTy.create = function create(properties) {
                    return new BamlTy(properties);
                };

                BamlTy.encode = function encode(message, writer, q) {
                    if (!writer)
                        writer = $Writer.create();
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    if (message.primitive != null && Object.hasOwnProperty.call(message, "primitive"))
                        $root.baml_bridge.cffi.v1.BamlTyPrimitive.encode(message.primitive, writer.uint32(10).fork(), q + 1).ldelim();
                    if (message.classTy != null && Object.hasOwnProperty.call(message, "classTy"))
                        $root.baml_bridge.cffi.v1.BamlTyClass.encode(message.classTy, writer.uint32(18).fork(), q + 1).ldelim();
                    if (message["enum"] != null && Object.hasOwnProperty.call(message, "enum"))
                        $root.baml_bridge.cffi.v1.BamlTyEnum.encode(message["enum"], writer.uint32(26).fork(), q + 1).ldelim();
                    if (message.list != null && Object.hasOwnProperty.call(message, "list"))
                        $root.baml_bridge.cffi.v1.BamlTyList.encode(message.list, writer.uint32(34).fork(), q + 1).ldelim();
                    if (message.map != null && Object.hasOwnProperty.call(message, "map"))
                        $root.baml_bridge.cffi.v1.BamlTyMap.encode(message.map, writer.uint32(42).fork(), q + 1).ldelim();
                    if (message.optional != null && Object.hasOwnProperty.call(message, "optional"))
                        $root.baml_bridge.cffi.v1.BamlTyOptional.encode(message.optional, writer.uint32(50).fork(), q + 1).ldelim();
                    if (message.union != null && Object.hasOwnProperty.call(message, "union"))
                        $root.baml_bridge.cffi.v1.BamlTyUnion.encode(message.union, writer.uint32(58).fork(), q + 1).ldelim();
                    if (message.literal != null && Object.hasOwnProperty.call(message, "literal"))
                        $root.baml_bridge.cffi.v1.BamlTyLiteral.encode(message.literal, writer.uint32(66).fork(), q + 1).ldelim();
                    if (message.typeAlias != null && Object.hasOwnProperty.call(message, "typeAlias"))
                        $root.baml_bridge.cffi.v1.BamlTyTypeAlias.encode(message.typeAlias, writer.uint32(74).fork(), q + 1).ldelim();
                    if (message.unknown != null && Object.hasOwnProperty.call(message, "unknown"))
                        $root.baml_bridge.cffi.v1.BamlTyUnknown.encode(message.unknown, writer.uint32(82).fork(), q + 1).ldelim();
                    if (message.media != null && Object.hasOwnProperty.call(message, "media"))
                        $root.baml_bridge.cffi.v1.BamlTyMedia.encode(message.media, writer.uint32(90).fork(), q + 1).ldelim();
                    if (message["interface"] != null && Object.hasOwnProperty.call(message, "interface"))
                        $root.baml_bridge.cffi.v1.BamlTyInterface.encode(message["interface"], writer.uint32(98).fork(), q + 1).ldelim();
                    if (message.enumVariant != null && Object.hasOwnProperty.call(message, "enumVariant"))
                        $root.baml_bridge.cffi.v1.BamlTyEnumVariant.encode(message.enumVariant, writer.uint32(106).fork(), q + 1).ldelim();
                    if (message["function"] != null && Object.hasOwnProperty.call(message, "function"))
                        $root.baml_bridge.cffi.v1.BamlTyFunction.encode(message["function"], writer.uint32(114).fork(), q + 1).ldelim();
                    if (message.future != null && Object.hasOwnProperty.call(message, "future"))
                        $root.baml_bridge.cffi.v1.BamlTyFuture.encode(message.future, writer.uint32(122).fork(), q + 1).ldelim();
                    if (message.metaType != null && Object.hasOwnProperty.call(message, "metaType"))
                        $root.baml_bridge.cffi.v1.BamlTyMetaType.encode(message.metaType, writer.uint32(138).fork(), q + 1).ldelim();
                    if (message.resource != null && Object.hasOwnProperty.call(message, "resource"))
                        $root.baml_bridge.cffi.v1.BamlTyResource.encode(message.resource, writer.uint32(146).fork(), q + 1).ldelim();
                    if (message.promptAst != null && Object.hasOwnProperty.call(message, "promptAst"))
                        $root.baml_bridge.cffi.v1.BamlTyPromptAst.encode(message.promptAst, writer.uint32(154).fork(), q + 1).ldelim();
                    if (message.typeVar != null && Object.hasOwnProperty.call(message, "typeVar"))
                        $root.baml_bridge.cffi.v1.BamlTyTypeVar.encode(message.typeVar, writer.uint32(178).fork(), q + 1).ldelim();
                    if (message.associatedTypeProjection != null && Object.hasOwnProperty.call(message, "associatedTypeProjection"))
                        $root.baml_bridge.cffi.v1.BamlTyAssociatedTypeProjection.encode(message.associatedTypeProjection, writer.uint32(186).fork(), q + 1).ldelim();
                    if (message.never != null && Object.hasOwnProperty.call(message, "never"))
                        $root.baml_bridge.cffi.v1.BamlTyNever.encode(message.never, writer.uint32(194).fork(), q + 1).ldelim();
                    if (message.tuple != null && Object.hasOwnProperty.call(message, "tuple"))
                        $root.baml_bridge.cffi.v1.BamlTyTuple.encode(message.tuple, writer.uint32(202).fork(), q + 1).ldelim();
                    return writer;
                };

                BamlTy.encodeDelimited = function encodeDelimited(message, writer) {
                    return this.encode(message, writer && writer.len ? writer.fork() : writer).ldelim();
                };

                BamlTy.decode = function decode(reader, length, error, long) {
                    if (!(reader instanceof $Reader))
                        reader = $Reader.create(reader);
                    if (long === undefined)
                        long = 0;
                    if (long > $Reader.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let end = length === undefined ? reader.len : reader.pos + length, message = new $root.baml_bridge.cffi.v1.BamlTy();
                    while (reader.pos < end) {
                        let tag = reader.uint32();
                        if (tag === error)
                            break;
                        switch (tag >>> 3) {
                        case 1: {
                                message.primitive = $root.baml_bridge.cffi.v1.BamlTyPrimitive.decode(reader, reader.uint32(), undefined, long + 1);
                                break;
                            }
                        case 2: {
                                message.classTy = $root.baml_bridge.cffi.v1.BamlTyClass.decode(reader, reader.uint32(), undefined, long + 1);
                                break;
                            }
                        case 3: {
                                message["enum"] = $root.baml_bridge.cffi.v1.BamlTyEnum.decode(reader, reader.uint32(), undefined, long + 1);
                                break;
                            }
                        case 4: {
                                message.list = $root.baml_bridge.cffi.v1.BamlTyList.decode(reader, reader.uint32(), undefined, long + 1);
                                break;
                            }
                        case 5: {
                                message.map = $root.baml_bridge.cffi.v1.BamlTyMap.decode(reader, reader.uint32(), undefined, long + 1);
                                break;
                            }
                        case 6: {
                                message.optional = $root.baml_bridge.cffi.v1.BamlTyOptional.decode(reader, reader.uint32(), undefined, long + 1);
                                break;
                            }
                        case 7: {
                                message.union = $root.baml_bridge.cffi.v1.BamlTyUnion.decode(reader, reader.uint32(), undefined, long + 1);
                                break;
                            }
                        case 8: {
                                message.literal = $root.baml_bridge.cffi.v1.BamlTyLiteral.decode(reader, reader.uint32(), undefined, long + 1);
                                break;
                            }
                        case 9: {
                                message.typeAlias = $root.baml_bridge.cffi.v1.BamlTyTypeAlias.decode(reader, reader.uint32(), undefined, long + 1);
                                break;
                            }
                        case 10: {
                                message.unknown = $root.baml_bridge.cffi.v1.BamlTyUnknown.decode(reader, reader.uint32(), undefined, long + 1);
                                break;
                            }
                        case 11: {
                                message.media = $root.baml_bridge.cffi.v1.BamlTyMedia.decode(reader, reader.uint32(), undefined, long + 1);
                                break;
                            }
                        case 12: {
                                message["interface"] = $root.baml_bridge.cffi.v1.BamlTyInterface.decode(reader, reader.uint32(), undefined, long + 1);
                                break;
                            }
                        case 13: {
                                message.enumVariant = $root.baml_bridge.cffi.v1.BamlTyEnumVariant.decode(reader, reader.uint32(), undefined, long + 1);
                                break;
                            }
                        case 14: {
                                message["function"] = $root.baml_bridge.cffi.v1.BamlTyFunction.decode(reader, reader.uint32(), undefined, long + 1);
                                break;
                            }
                        case 15: {
                                message.future = $root.baml_bridge.cffi.v1.BamlTyFuture.decode(reader, reader.uint32(), undefined, long + 1);
                                break;
                            }
                        case 17: {
                                message.metaType = $root.baml_bridge.cffi.v1.BamlTyMetaType.decode(reader, reader.uint32(), undefined, long + 1);
                                break;
                            }
                        case 18: {
                                message.resource = $root.baml_bridge.cffi.v1.BamlTyResource.decode(reader, reader.uint32(), undefined, long + 1);
                                break;
                            }
                        case 19: {
                                message.promptAst = $root.baml_bridge.cffi.v1.BamlTyPromptAst.decode(reader, reader.uint32(), undefined, long + 1);
                                break;
                            }
                        case 22: {
                                message.typeVar = $root.baml_bridge.cffi.v1.BamlTyTypeVar.decode(reader, reader.uint32(), undefined, long + 1);
                                break;
                            }
                        case 23: {
                                message.associatedTypeProjection = $root.baml_bridge.cffi.v1.BamlTyAssociatedTypeProjection.decode(reader, reader.uint32(), undefined, long + 1);
                                break;
                            }
                        case 24: {
                                message.never = $root.baml_bridge.cffi.v1.BamlTyNever.decode(reader, reader.uint32(), undefined, long + 1);
                                break;
                            }
                        case 25: {
                                message.tuple = $root.baml_bridge.cffi.v1.BamlTyTuple.decode(reader, reader.uint32(), undefined, long + 1);
                                break;
                            }
                        default:
                            reader.skipType(tag & 7, long);
                            break;
                        }
                    }
                    return message;
                };

                BamlTy.decodeDelimited = function decodeDelimited(reader) {
                    if (!(reader instanceof $Reader))
                        reader = new $Reader(reader);
                    return this.decode(reader, reader.uint32());
                };

                BamlTy.verify = function verify(message, long) {
                    if (typeof message !== "object" || message === null)
                        return "object expected";
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        return "maximum nesting depth exceeded";
                    let properties = {};
                    if (message.primitive != null && message.hasOwnProperty("primitive")) {
                        properties.ty = 1;
                        {
                            let error = $root.baml_bridge.cffi.v1.BamlTyPrimitive.verify(message.primitive, long + 1);
                            if (error)
                                return "primitive." + error;
                        }
                    }
                    if (message.classTy != null && message.hasOwnProperty("classTy")) {
                        if (properties.ty === 1)
                            return "ty: multiple values";
                        properties.ty = 1;
                        {
                            let error = $root.baml_bridge.cffi.v1.BamlTyClass.verify(message.classTy, long + 1);
                            if (error)
                                return "classTy." + error;
                        }
                    }
                    if (message["enum"] != null && message.hasOwnProperty("enum")) {
                        if (properties.ty === 1)
                            return "ty: multiple values";
                        properties.ty = 1;
                        {
                            let error = $root.baml_bridge.cffi.v1.BamlTyEnum.verify(message["enum"], long + 1);
                            if (error)
                                return "enum." + error;
                        }
                    }
                    if (message.list != null && message.hasOwnProperty("list")) {
                        if (properties.ty === 1)
                            return "ty: multiple values";
                        properties.ty = 1;
                        {
                            let error = $root.baml_bridge.cffi.v1.BamlTyList.verify(message.list, long + 1);
                            if (error)
                                return "list." + error;
                        }
                    }
                    if (message.map != null && message.hasOwnProperty("map")) {
                        if (properties.ty === 1)
                            return "ty: multiple values";
                        properties.ty = 1;
                        {
                            let error = $root.baml_bridge.cffi.v1.BamlTyMap.verify(message.map, long + 1);
                            if (error)
                                return "map." + error;
                        }
                    }
                    if (message.optional != null && message.hasOwnProperty("optional")) {
                        if (properties.ty === 1)
                            return "ty: multiple values";
                        properties.ty = 1;
                        {
                            let error = $root.baml_bridge.cffi.v1.BamlTyOptional.verify(message.optional, long + 1);
                            if (error)
                                return "optional." + error;
                        }
                    }
                    if (message.union != null && message.hasOwnProperty("union")) {
                        if (properties.ty === 1)
                            return "ty: multiple values";
                        properties.ty = 1;
                        {
                            let error = $root.baml_bridge.cffi.v1.BamlTyUnion.verify(message.union, long + 1);
                            if (error)
                                return "union." + error;
                        }
                    }
                    if (message.literal != null && message.hasOwnProperty("literal")) {
                        if (properties.ty === 1)
                            return "ty: multiple values";
                        properties.ty = 1;
                        {
                            let error = $root.baml_bridge.cffi.v1.BamlTyLiteral.verify(message.literal, long + 1);
                            if (error)
                                return "literal." + error;
                        }
                    }
                    if (message.typeAlias != null && message.hasOwnProperty("typeAlias")) {
                        if (properties.ty === 1)
                            return "ty: multiple values";
                        properties.ty = 1;
                        {
                            let error = $root.baml_bridge.cffi.v1.BamlTyTypeAlias.verify(message.typeAlias, long + 1);
                            if (error)
                                return "typeAlias." + error;
                        }
                    }
                    if (message.unknown != null && message.hasOwnProperty("unknown")) {
                        if (properties.ty === 1)
                            return "ty: multiple values";
                        properties.ty = 1;
                        {
                            let error = $root.baml_bridge.cffi.v1.BamlTyUnknown.verify(message.unknown, long + 1);
                            if (error)
                                return "unknown." + error;
                        }
                    }
                    if (message.media != null && message.hasOwnProperty("media")) {
                        if (properties.ty === 1)
                            return "ty: multiple values";
                        properties.ty = 1;
                        {
                            let error = $root.baml_bridge.cffi.v1.BamlTyMedia.verify(message.media, long + 1);
                            if (error)
                                return "media." + error;
                        }
                    }
                    if (message["interface"] != null && message.hasOwnProperty("interface")) {
                        if (properties.ty === 1)
                            return "ty: multiple values";
                        properties.ty = 1;
                        {
                            let error = $root.baml_bridge.cffi.v1.BamlTyInterface.verify(message["interface"], long + 1);
                            if (error)
                                return "interface." + error;
                        }
                    }
                    if (message.enumVariant != null && message.hasOwnProperty("enumVariant")) {
                        if (properties.ty === 1)
                            return "ty: multiple values";
                        properties.ty = 1;
                        {
                            let error = $root.baml_bridge.cffi.v1.BamlTyEnumVariant.verify(message.enumVariant, long + 1);
                            if (error)
                                return "enumVariant." + error;
                        }
                    }
                    if (message["function"] != null && message.hasOwnProperty("function")) {
                        if (properties.ty === 1)
                            return "ty: multiple values";
                        properties.ty = 1;
                        {
                            let error = $root.baml_bridge.cffi.v1.BamlTyFunction.verify(message["function"], long + 1);
                            if (error)
                                return "function." + error;
                        }
                    }
                    if (message.future != null && message.hasOwnProperty("future")) {
                        if (properties.ty === 1)
                            return "ty: multiple values";
                        properties.ty = 1;
                        {
                            let error = $root.baml_bridge.cffi.v1.BamlTyFuture.verify(message.future, long + 1);
                            if (error)
                                return "future." + error;
                        }
                    }
                    if (message.metaType != null && message.hasOwnProperty("metaType")) {
                        if (properties.ty === 1)
                            return "ty: multiple values";
                        properties.ty = 1;
                        {
                            let error = $root.baml_bridge.cffi.v1.BamlTyMetaType.verify(message.metaType, long + 1);
                            if (error)
                                return "metaType." + error;
                        }
                    }
                    if (message.resource != null && message.hasOwnProperty("resource")) {
                        if (properties.ty === 1)
                            return "ty: multiple values";
                        properties.ty = 1;
                        {
                            let error = $root.baml_bridge.cffi.v1.BamlTyResource.verify(message.resource, long + 1);
                            if (error)
                                return "resource." + error;
                        }
                    }
                    if (message.promptAst != null && message.hasOwnProperty("promptAst")) {
                        if (properties.ty === 1)
                            return "ty: multiple values";
                        properties.ty = 1;
                        {
                            let error = $root.baml_bridge.cffi.v1.BamlTyPromptAst.verify(message.promptAst, long + 1);
                            if (error)
                                return "promptAst." + error;
                        }
                    }
                    if (message.typeVar != null && message.hasOwnProperty("typeVar")) {
                        if (properties.ty === 1)
                            return "ty: multiple values";
                        properties.ty = 1;
                        {
                            let error = $root.baml_bridge.cffi.v1.BamlTyTypeVar.verify(message.typeVar, long + 1);
                            if (error)
                                return "typeVar." + error;
                        }
                    }
                    if (message.associatedTypeProjection != null && message.hasOwnProperty("associatedTypeProjection")) {
                        if (properties.ty === 1)
                            return "ty: multiple values";
                        properties.ty = 1;
                        {
                            let error = $root.baml_bridge.cffi.v1.BamlTyAssociatedTypeProjection.verify(message.associatedTypeProjection, long + 1);
                            if (error)
                                return "associatedTypeProjection." + error;
                        }
                    }
                    if (message.never != null && message.hasOwnProperty("never")) {
                        if (properties.ty === 1)
                            return "ty: multiple values";
                        properties.ty = 1;
                        {
                            let error = $root.baml_bridge.cffi.v1.BamlTyNever.verify(message.never, long + 1);
                            if (error)
                                return "never." + error;
                        }
                    }
                    if (message.tuple != null && message.hasOwnProperty("tuple")) {
                        if (properties.ty === 1)
                            return "ty: multiple values";
                        properties.ty = 1;
                        {
                            let error = $root.baml_bridge.cffi.v1.BamlTyTuple.verify(message.tuple, long + 1);
                            if (error)
                                return "tuple." + error;
                        }
                    }
                    return null;
                };

                BamlTy.fromObject = function fromObject(object, long) {
                    if (object instanceof $root.baml_bridge.cffi.v1.BamlTy)
                        return object;
                    if (!$util.isObject(object))
                        throw TypeError(".baml_bridge.cffi.v1.BamlTy: object expected");
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let message = new $root.baml_bridge.cffi.v1.BamlTy();
                    if (object.primitive != null) {
                        if (!$util.isObject(object.primitive))
                            throw TypeError(".baml_bridge.cffi.v1.BamlTy.primitive: object expected");
                        message.primitive = $root.baml_bridge.cffi.v1.BamlTyPrimitive.fromObject(object.primitive, long + 1);
                    }
                    if (object.classTy != null) {
                        if (!$util.isObject(object.classTy))
                            throw TypeError(".baml_bridge.cffi.v1.BamlTy.classTy: object expected");
                        message.classTy = $root.baml_bridge.cffi.v1.BamlTyClass.fromObject(object.classTy, long + 1);
                    }
                    if (object["enum"] != null) {
                        if (!$util.isObject(object["enum"]))
                            throw TypeError(".baml_bridge.cffi.v1.BamlTy.enum: object expected");
                        message["enum"] = $root.baml_bridge.cffi.v1.BamlTyEnum.fromObject(object["enum"], long + 1);
                    }
                    if (object.list != null) {
                        if (!$util.isObject(object.list))
                            throw TypeError(".baml_bridge.cffi.v1.BamlTy.list: object expected");
                        message.list = $root.baml_bridge.cffi.v1.BamlTyList.fromObject(object.list, long + 1);
                    }
                    if (object.map != null) {
                        if (!$util.isObject(object.map))
                            throw TypeError(".baml_bridge.cffi.v1.BamlTy.map: object expected");
                        message.map = $root.baml_bridge.cffi.v1.BamlTyMap.fromObject(object.map, long + 1);
                    }
                    if (object.optional != null) {
                        if (!$util.isObject(object.optional))
                            throw TypeError(".baml_bridge.cffi.v1.BamlTy.optional: object expected");
                        message.optional = $root.baml_bridge.cffi.v1.BamlTyOptional.fromObject(object.optional, long + 1);
                    }
                    if (object.union != null) {
                        if (!$util.isObject(object.union))
                            throw TypeError(".baml_bridge.cffi.v1.BamlTy.union: object expected");
                        message.union = $root.baml_bridge.cffi.v1.BamlTyUnion.fromObject(object.union, long + 1);
                    }
                    if (object.literal != null) {
                        if (!$util.isObject(object.literal))
                            throw TypeError(".baml_bridge.cffi.v1.BamlTy.literal: object expected");
                        message.literal = $root.baml_bridge.cffi.v1.BamlTyLiteral.fromObject(object.literal, long + 1);
                    }
                    if (object.typeAlias != null) {
                        if (!$util.isObject(object.typeAlias))
                            throw TypeError(".baml_bridge.cffi.v1.BamlTy.typeAlias: object expected");
                        message.typeAlias = $root.baml_bridge.cffi.v1.BamlTyTypeAlias.fromObject(object.typeAlias, long + 1);
                    }
                    if (object.unknown != null) {
                        if (!$util.isObject(object.unknown))
                            throw TypeError(".baml_bridge.cffi.v1.BamlTy.unknown: object expected");
                        message.unknown = $root.baml_bridge.cffi.v1.BamlTyUnknown.fromObject(object.unknown, long + 1);
                    }
                    if (object.media != null) {
                        if (!$util.isObject(object.media))
                            throw TypeError(".baml_bridge.cffi.v1.BamlTy.media: object expected");
                        message.media = $root.baml_bridge.cffi.v1.BamlTyMedia.fromObject(object.media, long + 1);
                    }
                    if (object["interface"] != null) {
                        if (!$util.isObject(object["interface"]))
                            throw TypeError(".baml_bridge.cffi.v1.BamlTy.interface: object expected");
                        message["interface"] = $root.baml_bridge.cffi.v1.BamlTyInterface.fromObject(object["interface"], long + 1);
                    }
                    if (object.enumVariant != null) {
                        if (!$util.isObject(object.enumVariant))
                            throw TypeError(".baml_bridge.cffi.v1.BamlTy.enumVariant: object expected");
                        message.enumVariant = $root.baml_bridge.cffi.v1.BamlTyEnumVariant.fromObject(object.enumVariant, long + 1);
                    }
                    if (object["function"] != null) {
                        if (!$util.isObject(object["function"]))
                            throw TypeError(".baml_bridge.cffi.v1.BamlTy.function: object expected");
                        message["function"] = $root.baml_bridge.cffi.v1.BamlTyFunction.fromObject(object["function"], long + 1);
                    }
                    if (object.future != null) {
                        if (!$util.isObject(object.future))
                            throw TypeError(".baml_bridge.cffi.v1.BamlTy.future: object expected");
                        message.future = $root.baml_bridge.cffi.v1.BamlTyFuture.fromObject(object.future, long + 1);
                    }
                    if (object.metaType != null) {
                        if (!$util.isObject(object.metaType))
                            throw TypeError(".baml_bridge.cffi.v1.BamlTy.metaType: object expected");
                        message.metaType = $root.baml_bridge.cffi.v1.BamlTyMetaType.fromObject(object.metaType, long + 1);
                    }
                    if (object.resource != null) {
                        if (!$util.isObject(object.resource))
                            throw TypeError(".baml_bridge.cffi.v1.BamlTy.resource: object expected");
                        message.resource = $root.baml_bridge.cffi.v1.BamlTyResource.fromObject(object.resource, long + 1);
                    }
                    if (object.promptAst != null) {
                        if (!$util.isObject(object.promptAst))
                            throw TypeError(".baml_bridge.cffi.v1.BamlTy.promptAst: object expected");
                        message.promptAst = $root.baml_bridge.cffi.v1.BamlTyPromptAst.fromObject(object.promptAst, long + 1);
                    }
                    if (object.typeVar != null) {
                        if (!$util.isObject(object.typeVar))
                            throw TypeError(".baml_bridge.cffi.v1.BamlTy.typeVar: object expected");
                        message.typeVar = $root.baml_bridge.cffi.v1.BamlTyTypeVar.fromObject(object.typeVar, long + 1);
                    }
                    if (object.associatedTypeProjection != null) {
                        if (!$util.isObject(object.associatedTypeProjection))
                            throw TypeError(".baml_bridge.cffi.v1.BamlTy.associatedTypeProjection: object expected");
                        message.associatedTypeProjection = $root.baml_bridge.cffi.v1.BamlTyAssociatedTypeProjection.fromObject(object.associatedTypeProjection, long + 1);
                    }
                    if (object.never != null) {
                        if (!$util.isObject(object.never))
                            throw TypeError(".baml_bridge.cffi.v1.BamlTy.never: object expected");
                        message.never = $root.baml_bridge.cffi.v1.BamlTyNever.fromObject(object.never, long + 1);
                    }
                    if (object.tuple != null) {
                        if (!$util.isObject(object.tuple))
                            throw TypeError(".baml_bridge.cffi.v1.BamlTy.tuple: object expected");
                        message.tuple = $root.baml_bridge.cffi.v1.BamlTyTuple.fromObject(object.tuple, long + 1);
                    }
                    return message;
                };

                BamlTy.toObject = function toObject(message, options, q) {
                    if (!options)
                        options = {};
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    let object = {};
                    if (message.primitive != null && message.hasOwnProperty("primitive")) {
                        object.primitive = $root.baml_bridge.cffi.v1.BamlTyPrimitive.toObject(message.primitive, options, q + 1);
                        if (options.oneofs)
                            object.ty = "primitive";
                    }
                    if (message.classTy != null && message.hasOwnProperty("classTy")) {
                        object.classTy = $root.baml_bridge.cffi.v1.BamlTyClass.toObject(message.classTy, options, q + 1);
                        if (options.oneofs)
                            object.ty = "classTy";
                    }
                    if (message["enum"] != null && message.hasOwnProperty("enum")) {
                        object["enum"] = $root.baml_bridge.cffi.v1.BamlTyEnum.toObject(message["enum"], options, q + 1);
                        if (options.oneofs)
                            object.ty = "enum";
                    }
                    if (message.list != null && message.hasOwnProperty("list")) {
                        object.list = $root.baml_bridge.cffi.v1.BamlTyList.toObject(message.list, options, q + 1);
                        if (options.oneofs)
                            object.ty = "list";
                    }
                    if (message.map != null && message.hasOwnProperty("map")) {
                        object.map = $root.baml_bridge.cffi.v1.BamlTyMap.toObject(message.map, options, q + 1);
                        if (options.oneofs)
                            object.ty = "map";
                    }
                    if (message.optional != null && message.hasOwnProperty("optional")) {
                        object.optional = $root.baml_bridge.cffi.v1.BamlTyOptional.toObject(message.optional, options, q + 1);
                        if (options.oneofs)
                            object.ty = "optional";
                    }
                    if (message.union != null && message.hasOwnProperty("union")) {
                        object.union = $root.baml_bridge.cffi.v1.BamlTyUnion.toObject(message.union, options, q + 1);
                        if (options.oneofs)
                            object.ty = "union";
                    }
                    if (message.literal != null && message.hasOwnProperty("literal")) {
                        object.literal = $root.baml_bridge.cffi.v1.BamlTyLiteral.toObject(message.literal, options, q + 1);
                        if (options.oneofs)
                            object.ty = "literal";
                    }
                    if (message.typeAlias != null && message.hasOwnProperty("typeAlias")) {
                        object.typeAlias = $root.baml_bridge.cffi.v1.BamlTyTypeAlias.toObject(message.typeAlias, options, q + 1);
                        if (options.oneofs)
                            object.ty = "typeAlias";
                    }
                    if (message.unknown != null && message.hasOwnProperty("unknown")) {
                        object.unknown = $root.baml_bridge.cffi.v1.BamlTyUnknown.toObject(message.unknown, options, q + 1);
                        if (options.oneofs)
                            object.ty = "unknown";
                    }
                    if (message.media != null && message.hasOwnProperty("media")) {
                        object.media = $root.baml_bridge.cffi.v1.BamlTyMedia.toObject(message.media, options, q + 1);
                        if (options.oneofs)
                            object.ty = "media";
                    }
                    if (message["interface"] != null && message.hasOwnProperty("interface")) {
                        object["interface"] = $root.baml_bridge.cffi.v1.BamlTyInterface.toObject(message["interface"], options, q + 1);
                        if (options.oneofs)
                            object.ty = "interface";
                    }
                    if (message.enumVariant != null && message.hasOwnProperty("enumVariant")) {
                        object.enumVariant = $root.baml_bridge.cffi.v1.BamlTyEnumVariant.toObject(message.enumVariant, options, q + 1);
                        if (options.oneofs)
                            object.ty = "enumVariant";
                    }
                    if (message["function"] != null && message.hasOwnProperty("function")) {
                        object["function"] = $root.baml_bridge.cffi.v1.BamlTyFunction.toObject(message["function"], options, q + 1);
                        if (options.oneofs)
                            object.ty = "function";
                    }
                    if (message.future != null && message.hasOwnProperty("future")) {
                        object.future = $root.baml_bridge.cffi.v1.BamlTyFuture.toObject(message.future, options, q + 1);
                        if (options.oneofs)
                            object.ty = "future";
                    }
                    if (message.metaType != null && message.hasOwnProperty("metaType")) {
                        object.metaType = $root.baml_bridge.cffi.v1.BamlTyMetaType.toObject(message.metaType, options, q + 1);
                        if (options.oneofs)
                            object.ty = "metaType";
                    }
                    if (message.resource != null && message.hasOwnProperty("resource")) {
                        object.resource = $root.baml_bridge.cffi.v1.BamlTyResource.toObject(message.resource, options, q + 1);
                        if (options.oneofs)
                            object.ty = "resource";
                    }
                    if (message.promptAst != null && message.hasOwnProperty("promptAst")) {
                        object.promptAst = $root.baml_bridge.cffi.v1.BamlTyPromptAst.toObject(message.promptAst, options, q + 1);
                        if (options.oneofs)
                            object.ty = "promptAst";
                    }
                    if (message.typeVar != null && message.hasOwnProperty("typeVar")) {
                        object.typeVar = $root.baml_bridge.cffi.v1.BamlTyTypeVar.toObject(message.typeVar, options, q + 1);
                        if (options.oneofs)
                            object.ty = "typeVar";
                    }
                    if (message.associatedTypeProjection != null && message.hasOwnProperty("associatedTypeProjection")) {
                        object.associatedTypeProjection = $root.baml_bridge.cffi.v1.BamlTyAssociatedTypeProjection.toObject(message.associatedTypeProjection, options, q + 1);
                        if (options.oneofs)
                            object.ty = "associatedTypeProjection";
                    }
                    if (message.never != null && message.hasOwnProperty("never")) {
                        object.never = $root.baml_bridge.cffi.v1.BamlTyNever.toObject(message.never, options, q + 1);
                        if (options.oneofs)
                            object.ty = "never";
                    }
                    if (message.tuple != null && message.hasOwnProperty("tuple")) {
                        object.tuple = $root.baml_bridge.cffi.v1.BamlTyTuple.toObject(message.tuple, options, q + 1);
                        if (options.oneofs)
                            object.ty = "tuple";
                    }
                    return object;
                };

                BamlTy.prototype.toJSON = function toJSON() {
                    return this.constructor.toObject(this, $protobuf.util.toJSONOptions);
                };

                BamlTy.getTypeUrl = function getTypeUrl(typeUrlPrefix) {
                    if (typeUrlPrefix === undefined) {
                        typeUrlPrefix = "type.googleapis.com";
                    }
                    return typeUrlPrefix + "/baml_bridge.cffi.v1.BamlTy";
                };

                return BamlTy;
            })();

            v1.BamlTyPrimitiveKind = (function() {
                const valuesById = {}, values = Object.create(valuesById);
                values[valuesById[0] = "BAML_TY_PRIMITIVE_UNSPECIFIED"] = 0;
                values[valuesById[1] = "BAML_TY_PRIMITIVE_STRING"] = 1;
                values[valuesById[2] = "BAML_TY_PRIMITIVE_INT"] = 2;
                values[valuesById[3] = "BAML_TY_PRIMITIVE_FLOAT"] = 3;
                values[valuesById[4] = "BAML_TY_PRIMITIVE_BOOL"] = 4;
                values[valuesById[5] = "BAML_TY_PRIMITIVE_NULL"] = 5;
                values[valuesById[6] = "BAML_TY_PRIMITIVE_BYTES"] = 6;
                values[valuesById[7] = "BAML_TY_PRIMITIVE_BIGINT"] = 7;
                return values;
            })();

            v1.BamlTyPrimitive = (function() {

                function BamlTyPrimitive(properties) {
                    if (properties)
                        for (let keys = Object.keys(properties), i = 0; i < keys.length; ++i)
                            if (properties[keys[i]] != null && keys[i] !== "__proto__")
                                this[keys[i]] = properties[keys[i]];
                }

                BamlTyPrimitive.prototype.kind = 0;

                BamlTyPrimitive.create = function create(properties) {
                    return new BamlTyPrimitive(properties);
                };

                BamlTyPrimitive.encode = function encode(message, writer, q) {
                    if (!writer)
                        writer = $Writer.create();
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    if (message.kind != null && Object.hasOwnProperty.call(message, "kind"))
                        writer.uint32(8).int32(message.kind);
                    return writer;
                };

                BamlTyPrimitive.encodeDelimited = function encodeDelimited(message, writer) {
                    return this.encode(message, writer && writer.len ? writer.fork() : writer).ldelim();
                };

                BamlTyPrimitive.decode = function decode(reader, length, error, long) {
                    if (!(reader instanceof $Reader))
                        reader = $Reader.create(reader);
                    if (long === undefined)
                        long = 0;
                    if (long > $Reader.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let end = length === undefined ? reader.len : reader.pos + length, message = new $root.baml_bridge.cffi.v1.BamlTyPrimitive();
                    while (reader.pos < end) {
                        let tag = reader.uint32();
                        if (tag === error)
                            break;
                        switch (tag >>> 3) {
                        case 1: {
                                message.kind = reader.int32();
                                break;
                            }
                        default:
                            reader.skipType(tag & 7, long);
                            break;
                        }
                    }
                    return message;
                };

                BamlTyPrimitive.decodeDelimited = function decodeDelimited(reader) {
                    if (!(reader instanceof $Reader))
                        reader = new $Reader(reader);
                    return this.decode(reader, reader.uint32());
                };

                BamlTyPrimitive.verify = function verify(message, long) {
                    if (typeof message !== "object" || message === null)
                        return "object expected";
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        return "maximum nesting depth exceeded";
                    if (message.kind != null && message.hasOwnProperty("kind"))
                        switch (message.kind) {
                        default:
                            return "kind: enum value expected";
                        case 0:
                        case 1:
                        case 2:
                        case 3:
                        case 4:
                        case 5:
                        case 6:
                        case 7:
                            break;
                        }
                    return null;
                };

                BamlTyPrimitive.fromObject = function fromObject(object, long) {
                    if (object instanceof $root.baml_bridge.cffi.v1.BamlTyPrimitive)
                        return object;
                    if (!$util.isObject(object))
                        throw TypeError(".baml_bridge.cffi.v1.BamlTyPrimitive: object expected");
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let message = new $root.baml_bridge.cffi.v1.BamlTyPrimitive();
                    switch (object.kind) {
                    default:
                        if (typeof object.kind === "number") {
                            message.kind = object.kind;
                            break;
                        }
                        break;
                    case "BAML_TY_PRIMITIVE_UNSPECIFIED":
                    case 0:
                        message.kind = 0;
                        break;
                    case "BAML_TY_PRIMITIVE_STRING":
                    case 1:
                        message.kind = 1;
                        break;
                    case "BAML_TY_PRIMITIVE_INT":
                    case 2:
                        message.kind = 2;
                        break;
                    case "BAML_TY_PRIMITIVE_FLOAT":
                    case 3:
                        message.kind = 3;
                        break;
                    case "BAML_TY_PRIMITIVE_BOOL":
                    case 4:
                        message.kind = 4;
                        break;
                    case "BAML_TY_PRIMITIVE_NULL":
                    case 5:
                        message.kind = 5;
                        break;
                    case "BAML_TY_PRIMITIVE_BYTES":
                    case 6:
                        message.kind = 6;
                        break;
                    case "BAML_TY_PRIMITIVE_BIGINT":
                    case 7:
                        message.kind = 7;
                        break;
                    }
                    return message;
                };

                BamlTyPrimitive.toObject = function toObject(message, options, q) {
                    if (!options)
                        options = {};
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    let object = {};
                    if (options.defaults)
                        object.kind = options.enums === String ? "BAML_TY_PRIMITIVE_UNSPECIFIED" : 0;
                    if (message.kind != null && message.hasOwnProperty("kind"))
                        object.kind = options.enums === String ? $root.baml_bridge.cffi.v1.BamlTyPrimitiveKind[message.kind] === undefined ? message.kind : $root.baml_bridge.cffi.v1.BamlTyPrimitiveKind[message.kind] : message.kind;
                    return object;
                };

                BamlTyPrimitive.prototype.toJSON = function toJSON() {
                    return this.constructor.toObject(this, $protobuf.util.toJSONOptions);
                };

                BamlTyPrimitive.getTypeUrl = function getTypeUrl(typeUrlPrefix) {
                    if (typeUrlPrefix === undefined) {
                        typeUrlPrefix = "type.googleapis.com";
                    }
                    return typeUrlPrefix + "/baml_bridge.cffi.v1.BamlTyPrimitive";
                };

                return BamlTyPrimitive;
            })();

            v1.BamlTyClass = (function() {

                function BamlTyClass(properties) {
                    this.typeArgs = [];
                    if (properties)
                        for (let keys = Object.keys(properties), i = 0; i < keys.length; ++i)
                            if (properties[keys[i]] != null && keys[i] !== "__proto__")
                                this[keys[i]] = properties[keys[i]];
                }

                BamlTyClass.prototype.name = null;

                BamlTyClass.prototype.live = null;

                BamlTyClass.prototype.anonymousLabel = null;

                BamlTyClass.prototype.typeArgs = $util.emptyArray;

                let $oneOfFields;

                Object.defineProperty(BamlTyClass.prototype, "head", {
                    get: $util.oneOfGetter($oneOfFields = ["name", "live", "anonymousLabel"]),
                    set: $util.oneOfSetter($oneOfFields)
                });

                BamlTyClass.create = function create(properties) {
                    return new BamlTyClass(properties);
                };

                BamlTyClass.encode = function encode(message, writer, q) {
                    if (!writer)
                        writer = $Writer.create();
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    if (message.name != null && Object.hasOwnProperty.call(message, "name"))
                        writer.uint32(10).string(message.name);
                    if (message.typeArgs != null && message.typeArgs.length)
                        for (let i = 0; i < message.typeArgs.length; ++i)
                            $root.baml_bridge.cffi.v1.BamlTy.encode(message.typeArgs[i], writer.uint32(18).fork(), q + 1).ldelim();
                    if (message.live != null && Object.hasOwnProperty.call(message, "live"))
                        writer.uint32(24).uint64(message.live);
                    if (message.anonymousLabel != null && Object.hasOwnProperty.call(message, "anonymousLabel"))
                        writer.uint32(34).string(message.anonymousLabel);
                    return writer;
                };

                BamlTyClass.encodeDelimited = function encodeDelimited(message, writer) {
                    return this.encode(message, writer && writer.len ? writer.fork() : writer).ldelim();
                };

                BamlTyClass.decode = function decode(reader, length, error, long) {
                    if (!(reader instanceof $Reader))
                        reader = $Reader.create(reader);
                    if (long === undefined)
                        long = 0;
                    if (long > $Reader.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let end = length === undefined ? reader.len : reader.pos + length, message = new $root.baml_bridge.cffi.v1.BamlTyClass();
                    while (reader.pos < end) {
                        let tag = reader.uint32();
                        if (tag === error)
                            break;
                        switch (tag >>> 3) {
                        case 1: {
                                message.name = reader.string();
                                break;
                            }
                        case 3: {
                                message.live = reader.uint64();
                                break;
                            }
                        case 4: {
                                message.anonymousLabel = reader.string();
                                break;
                            }
                        case 2: {
                                if (!(message.typeArgs && message.typeArgs.length))
                                    message.typeArgs = [];
                                message.typeArgs.push($root.baml_bridge.cffi.v1.BamlTy.decode(reader, reader.uint32(), undefined, long + 1));
                                break;
                            }
                        default:
                            reader.skipType(tag & 7, long);
                            break;
                        }
                    }
                    return message;
                };

                BamlTyClass.decodeDelimited = function decodeDelimited(reader) {
                    if (!(reader instanceof $Reader))
                        reader = new $Reader(reader);
                    return this.decode(reader, reader.uint32());
                };

                BamlTyClass.verify = function verify(message, long) {
                    if (typeof message !== "object" || message === null)
                        return "object expected";
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        return "maximum nesting depth exceeded";
                    let properties = {};
                    if (message.name != null && message.hasOwnProperty("name")) {
                        properties.head = 1;
                        if (!$util.isString(message.name))
                            return "name: string expected";
                    }
                    if (message.live != null && message.hasOwnProperty("live")) {
                        if (properties.head === 1)
                            return "head: multiple values";
                        properties.head = 1;
                        if (!$util.isInteger(message.live) && !(message.live && $util.isInteger(message.live.low) && $util.isInteger(message.live.high)))
                            return "live: integer|Long expected";
                    }
                    if (message.anonymousLabel != null && message.hasOwnProperty("anonymousLabel")) {
                        if (properties.head === 1)
                            return "head: multiple values";
                        properties.head = 1;
                        if (!$util.isString(message.anonymousLabel))
                            return "anonymousLabel: string expected";
                    }
                    if (message.typeArgs != null && message.hasOwnProperty("typeArgs")) {
                        if (!Array.isArray(message.typeArgs))
                            return "typeArgs: array expected";
                        for (let i = 0; i < message.typeArgs.length; ++i) {
                            let error = $root.baml_bridge.cffi.v1.BamlTy.verify(message.typeArgs[i], long + 1);
                            if (error)
                                return "typeArgs." + error;
                        }
                    }
                    return null;
                };

                BamlTyClass.fromObject = function fromObject(object, long) {
                    if (object instanceof $root.baml_bridge.cffi.v1.BamlTyClass)
                        return object;
                    if (!$util.isObject(object))
                        throw TypeError(".baml_bridge.cffi.v1.BamlTyClass: object expected");
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let message = new $root.baml_bridge.cffi.v1.BamlTyClass();
                    if (object.name != null)
                        message.name = String(object.name);
                    if (object.live != null)
                        if ($util.Long)
                            message.live = $util.Long.fromValue(object.live, true);
                        else if (typeof object.live === "string")
                            message.live = parseInt(object.live, 10);
                        else if (typeof object.live === "number")
                            message.live = object.live;
                        else if (typeof object.live === "object")
                            message.live = new $util.LongBits(object.live.low >>> 0, object.live.high >>> 0).toNumber(true);
                    if (object.anonymousLabel != null)
                        message.anonymousLabel = String(object.anonymousLabel);
                    if (object.typeArgs) {
                        if (!Array.isArray(object.typeArgs))
                            throw TypeError(".baml_bridge.cffi.v1.BamlTyClass.typeArgs: array expected");
                        message.typeArgs = [];
                        for (let i = 0; i < object.typeArgs.length; ++i) {
                            if (!$util.isObject(object.typeArgs[i]))
                                throw TypeError(".baml_bridge.cffi.v1.BamlTyClass.typeArgs: object expected");
                            message.typeArgs[i] = $root.baml_bridge.cffi.v1.BamlTy.fromObject(object.typeArgs[i], long + 1);
                        }
                    }
                    return message;
                };

                BamlTyClass.toObject = function toObject(message, options, q) {
                    if (!options)
                        options = {};
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    let object = {};
                    if (options.arrays || options.defaults)
                        object.typeArgs = [];
                    if (message.name != null && message.hasOwnProperty("name")) {
                        object.name = message.name;
                        if (options.oneofs)
                            object.head = "name";
                    }
                    if (message.typeArgs && message.typeArgs.length) {
                        object.typeArgs = [];
                        for (let j = 0; j < message.typeArgs.length; ++j)
                            object.typeArgs[j] = $root.baml_bridge.cffi.v1.BamlTy.toObject(message.typeArgs[j], options, q + 1);
                    }
                    if (message.live != null && message.hasOwnProperty("live")) {
                        if (typeof BigInt !== "undefined" && options.longs === BigInt)
                            object.live = typeof message.live === "number" ? BigInt(message.live) : $util.Long.fromBits(message.live.low >>> 0, message.live.high >>> 0, true).toBigInt();
                        else if (typeof message.live === "number")
                            object.live = options.longs === String ? String(message.live) : message.live;
                        else
                            object.live = options.longs === String ? $util.Long.prototype.toString.call(message.live) : options.longs === Number ? new $util.LongBits(message.live.low >>> 0, message.live.high >>> 0).toNumber(true) : message.live;
                        if (options.oneofs)
                            object.head = "live";
                    }
                    if (message.anonymousLabel != null && message.hasOwnProperty("anonymousLabel")) {
                        object.anonymousLabel = message.anonymousLabel;
                        if (options.oneofs)
                            object.head = "anonymousLabel";
                    }
                    return object;
                };

                BamlTyClass.prototype.toJSON = function toJSON() {
                    return this.constructor.toObject(this, $protobuf.util.toJSONOptions);
                };

                BamlTyClass.getTypeUrl = function getTypeUrl(typeUrlPrefix) {
                    if (typeUrlPrefix === undefined) {
                        typeUrlPrefix = "type.googleapis.com";
                    }
                    return typeUrlPrefix + "/baml_bridge.cffi.v1.BamlTyClass";
                };

                return BamlTyClass;
            })();

            v1.BamlTyTypeAlias = (function() {

                function BamlTyTypeAlias(properties) {
                    this.typeArgs = [];
                    if (properties)
                        for (let keys = Object.keys(properties), i = 0; i < keys.length; ++i)
                            if (properties[keys[i]] != null && keys[i] !== "__proto__")
                                this[keys[i]] = properties[keys[i]];
                }

                BamlTyTypeAlias.prototype.name = null;

                BamlTyTypeAlias.prototype.live = null;

                BamlTyTypeAlias.prototype.anonymousLabel = null;

                BamlTyTypeAlias.prototype.typeArgs = $util.emptyArray;

                let $oneOfFields;

                Object.defineProperty(BamlTyTypeAlias.prototype, "head", {
                    get: $util.oneOfGetter($oneOfFields = ["name", "live", "anonymousLabel"]),
                    set: $util.oneOfSetter($oneOfFields)
                });

                BamlTyTypeAlias.create = function create(properties) {
                    return new BamlTyTypeAlias(properties);
                };

                BamlTyTypeAlias.encode = function encode(message, writer, q) {
                    if (!writer)
                        writer = $Writer.create();
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    if (message.name != null && Object.hasOwnProperty.call(message, "name"))
                        writer.uint32(10).string(message.name);
                    if (message.typeArgs != null && message.typeArgs.length)
                        for (let i = 0; i < message.typeArgs.length; ++i)
                            $root.baml_bridge.cffi.v1.BamlTy.encode(message.typeArgs[i], writer.uint32(18).fork(), q + 1).ldelim();
                    if (message.live != null && Object.hasOwnProperty.call(message, "live"))
                        writer.uint32(24).uint64(message.live);
                    if (message.anonymousLabel != null && Object.hasOwnProperty.call(message, "anonymousLabel"))
                        writer.uint32(34).string(message.anonymousLabel);
                    return writer;
                };

                BamlTyTypeAlias.encodeDelimited = function encodeDelimited(message, writer) {
                    return this.encode(message, writer && writer.len ? writer.fork() : writer).ldelim();
                };

                BamlTyTypeAlias.decode = function decode(reader, length, error, long) {
                    if (!(reader instanceof $Reader))
                        reader = $Reader.create(reader);
                    if (long === undefined)
                        long = 0;
                    if (long > $Reader.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let end = length === undefined ? reader.len : reader.pos + length, message = new $root.baml_bridge.cffi.v1.BamlTyTypeAlias();
                    while (reader.pos < end) {
                        let tag = reader.uint32();
                        if (tag === error)
                            break;
                        switch (tag >>> 3) {
                        case 1: {
                                message.name = reader.string();
                                break;
                            }
                        case 3: {
                                message.live = reader.uint64();
                                break;
                            }
                        case 4: {
                                message.anonymousLabel = reader.string();
                                break;
                            }
                        case 2: {
                                if (!(message.typeArgs && message.typeArgs.length))
                                    message.typeArgs = [];
                                message.typeArgs.push($root.baml_bridge.cffi.v1.BamlTy.decode(reader, reader.uint32(), undefined, long + 1));
                                break;
                            }
                        default:
                            reader.skipType(tag & 7, long);
                            break;
                        }
                    }
                    return message;
                };

                BamlTyTypeAlias.decodeDelimited = function decodeDelimited(reader) {
                    if (!(reader instanceof $Reader))
                        reader = new $Reader(reader);
                    return this.decode(reader, reader.uint32());
                };

                BamlTyTypeAlias.verify = function verify(message, long) {
                    if (typeof message !== "object" || message === null)
                        return "object expected";
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        return "maximum nesting depth exceeded";
                    let properties = {};
                    if (message.name != null && message.hasOwnProperty("name")) {
                        properties.head = 1;
                        if (!$util.isString(message.name))
                            return "name: string expected";
                    }
                    if (message.live != null && message.hasOwnProperty("live")) {
                        if (properties.head === 1)
                            return "head: multiple values";
                        properties.head = 1;
                        if (!$util.isInteger(message.live) && !(message.live && $util.isInteger(message.live.low) && $util.isInteger(message.live.high)))
                            return "live: integer|Long expected";
                    }
                    if (message.anonymousLabel != null && message.hasOwnProperty("anonymousLabel")) {
                        if (properties.head === 1)
                            return "head: multiple values";
                        properties.head = 1;
                        if (!$util.isString(message.anonymousLabel))
                            return "anonymousLabel: string expected";
                    }
                    if (message.typeArgs != null && message.hasOwnProperty("typeArgs")) {
                        if (!Array.isArray(message.typeArgs))
                            return "typeArgs: array expected";
                        for (let i = 0; i < message.typeArgs.length; ++i) {
                            let error = $root.baml_bridge.cffi.v1.BamlTy.verify(message.typeArgs[i], long + 1);
                            if (error)
                                return "typeArgs." + error;
                        }
                    }
                    return null;
                };

                BamlTyTypeAlias.fromObject = function fromObject(object, long) {
                    if (object instanceof $root.baml_bridge.cffi.v1.BamlTyTypeAlias)
                        return object;
                    if (!$util.isObject(object))
                        throw TypeError(".baml_bridge.cffi.v1.BamlTyTypeAlias: object expected");
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let message = new $root.baml_bridge.cffi.v1.BamlTyTypeAlias();
                    if (object.name != null)
                        message.name = String(object.name);
                    if (object.live != null)
                        if ($util.Long)
                            message.live = $util.Long.fromValue(object.live, true);
                        else if (typeof object.live === "string")
                            message.live = parseInt(object.live, 10);
                        else if (typeof object.live === "number")
                            message.live = object.live;
                        else if (typeof object.live === "object")
                            message.live = new $util.LongBits(object.live.low >>> 0, object.live.high >>> 0).toNumber(true);
                    if (object.anonymousLabel != null)
                        message.anonymousLabel = String(object.anonymousLabel);
                    if (object.typeArgs) {
                        if (!Array.isArray(object.typeArgs))
                            throw TypeError(".baml_bridge.cffi.v1.BamlTyTypeAlias.typeArgs: array expected");
                        message.typeArgs = [];
                        for (let i = 0; i < object.typeArgs.length; ++i) {
                            if (!$util.isObject(object.typeArgs[i]))
                                throw TypeError(".baml_bridge.cffi.v1.BamlTyTypeAlias.typeArgs: object expected");
                            message.typeArgs[i] = $root.baml_bridge.cffi.v1.BamlTy.fromObject(object.typeArgs[i], long + 1);
                        }
                    }
                    return message;
                };

                BamlTyTypeAlias.toObject = function toObject(message, options, q) {
                    if (!options)
                        options = {};
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    let object = {};
                    if (options.arrays || options.defaults)
                        object.typeArgs = [];
                    if (message.name != null && message.hasOwnProperty("name")) {
                        object.name = message.name;
                        if (options.oneofs)
                            object.head = "name";
                    }
                    if (message.typeArgs && message.typeArgs.length) {
                        object.typeArgs = [];
                        for (let j = 0; j < message.typeArgs.length; ++j)
                            object.typeArgs[j] = $root.baml_bridge.cffi.v1.BamlTy.toObject(message.typeArgs[j], options, q + 1);
                    }
                    if (message.live != null && message.hasOwnProperty("live")) {
                        if (typeof BigInt !== "undefined" && options.longs === BigInt)
                            object.live = typeof message.live === "number" ? BigInt(message.live) : $util.Long.fromBits(message.live.low >>> 0, message.live.high >>> 0, true).toBigInt();
                        else if (typeof message.live === "number")
                            object.live = options.longs === String ? String(message.live) : message.live;
                        else
                            object.live = options.longs === String ? $util.Long.prototype.toString.call(message.live) : options.longs === Number ? new $util.LongBits(message.live.low >>> 0, message.live.high >>> 0).toNumber(true) : message.live;
                        if (options.oneofs)
                            object.head = "live";
                    }
                    if (message.anonymousLabel != null && message.hasOwnProperty("anonymousLabel")) {
                        object.anonymousLabel = message.anonymousLabel;
                        if (options.oneofs)
                            object.head = "anonymousLabel";
                    }
                    return object;
                };

                BamlTyTypeAlias.prototype.toJSON = function toJSON() {
                    return this.constructor.toObject(this, $protobuf.util.toJSONOptions);
                };

                BamlTyTypeAlias.getTypeUrl = function getTypeUrl(typeUrlPrefix) {
                    if (typeUrlPrefix === undefined) {
                        typeUrlPrefix = "type.googleapis.com";
                    }
                    return typeUrlPrefix + "/baml_bridge.cffi.v1.BamlTyTypeAlias";
                };

                return BamlTyTypeAlias;
            })();

            v1.BamlTyEnum = (function() {

                function BamlTyEnum(properties) {
                    if (properties)
                        for (let keys = Object.keys(properties), i = 0; i < keys.length; ++i)
                            if (properties[keys[i]] != null && keys[i] !== "__proto__")
                                this[keys[i]] = properties[keys[i]];
                }

                BamlTyEnum.prototype.name = null;

                BamlTyEnum.prototype.live = null;

                BamlTyEnum.prototype.anonymousLabel = null;

                let $oneOfFields;

                Object.defineProperty(BamlTyEnum.prototype, "head", {
                    get: $util.oneOfGetter($oneOfFields = ["name", "live", "anonymousLabel"]),
                    set: $util.oneOfSetter($oneOfFields)
                });

                BamlTyEnum.create = function create(properties) {
                    return new BamlTyEnum(properties);
                };

                BamlTyEnum.encode = function encode(message, writer, q) {
                    if (!writer)
                        writer = $Writer.create();
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    if (message.name != null && Object.hasOwnProperty.call(message, "name"))
                        writer.uint32(10).string(message.name);
                    if (message.live != null && Object.hasOwnProperty.call(message, "live"))
                        writer.uint32(16).uint64(message.live);
                    if (message.anonymousLabel != null && Object.hasOwnProperty.call(message, "anonymousLabel"))
                        writer.uint32(26).string(message.anonymousLabel);
                    return writer;
                };

                BamlTyEnum.encodeDelimited = function encodeDelimited(message, writer) {
                    return this.encode(message, writer && writer.len ? writer.fork() : writer).ldelim();
                };

                BamlTyEnum.decode = function decode(reader, length, error, long) {
                    if (!(reader instanceof $Reader))
                        reader = $Reader.create(reader);
                    if (long === undefined)
                        long = 0;
                    if (long > $Reader.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let end = length === undefined ? reader.len : reader.pos + length, message = new $root.baml_bridge.cffi.v1.BamlTyEnum();
                    while (reader.pos < end) {
                        let tag = reader.uint32();
                        if (tag === error)
                            break;
                        switch (tag >>> 3) {
                        case 1: {
                                message.name = reader.string();
                                break;
                            }
                        case 2: {
                                message.live = reader.uint64();
                                break;
                            }
                        case 3: {
                                message.anonymousLabel = reader.string();
                                break;
                            }
                        default:
                            reader.skipType(tag & 7, long);
                            break;
                        }
                    }
                    return message;
                };

                BamlTyEnum.decodeDelimited = function decodeDelimited(reader) {
                    if (!(reader instanceof $Reader))
                        reader = new $Reader(reader);
                    return this.decode(reader, reader.uint32());
                };

                BamlTyEnum.verify = function verify(message, long) {
                    if (typeof message !== "object" || message === null)
                        return "object expected";
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        return "maximum nesting depth exceeded";
                    let properties = {};
                    if (message.name != null && message.hasOwnProperty("name")) {
                        properties.head = 1;
                        if (!$util.isString(message.name))
                            return "name: string expected";
                    }
                    if (message.live != null && message.hasOwnProperty("live")) {
                        if (properties.head === 1)
                            return "head: multiple values";
                        properties.head = 1;
                        if (!$util.isInteger(message.live) && !(message.live && $util.isInteger(message.live.low) && $util.isInteger(message.live.high)))
                            return "live: integer|Long expected";
                    }
                    if (message.anonymousLabel != null && message.hasOwnProperty("anonymousLabel")) {
                        if (properties.head === 1)
                            return "head: multiple values";
                        properties.head = 1;
                        if (!$util.isString(message.anonymousLabel))
                            return "anonymousLabel: string expected";
                    }
                    return null;
                };

                BamlTyEnum.fromObject = function fromObject(object, long) {
                    if (object instanceof $root.baml_bridge.cffi.v1.BamlTyEnum)
                        return object;
                    if (!$util.isObject(object))
                        throw TypeError(".baml_bridge.cffi.v1.BamlTyEnum: object expected");
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let message = new $root.baml_bridge.cffi.v1.BamlTyEnum();
                    if (object.name != null)
                        message.name = String(object.name);
                    if (object.live != null)
                        if ($util.Long)
                            message.live = $util.Long.fromValue(object.live, true);
                        else if (typeof object.live === "string")
                            message.live = parseInt(object.live, 10);
                        else if (typeof object.live === "number")
                            message.live = object.live;
                        else if (typeof object.live === "object")
                            message.live = new $util.LongBits(object.live.low >>> 0, object.live.high >>> 0).toNumber(true);
                    if (object.anonymousLabel != null)
                        message.anonymousLabel = String(object.anonymousLabel);
                    return message;
                };

                BamlTyEnum.toObject = function toObject(message, options, q) {
                    if (!options)
                        options = {};
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    let object = {};
                    if (message.name != null && message.hasOwnProperty("name")) {
                        object.name = message.name;
                        if (options.oneofs)
                            object.head = "name";
                    }
                    if (message.live != null && message.hasOwnProperty("live")) {
                        if (typeof BigInt !== "undefined" && options.longs === BigInt)
                            object.live = typeof message.live === "number" ? BigInt(message.live) : $util.Long.fromBits(message.live.low >>> 0, message.live.high >>> 0, true).toBigInt();
                        else if (typeof message.live === "number")
                            object.live = options.longs === String ? String(message.live) : message.live;
                        else
                            object.live = options.longs === String ? $util.Long.prototype.toString.call(message.live) : options.longs === Number ? new $util.LongBits(message.live.low >>> 0, message.live.high >>> 0).toNumber(true) : message.live;
                        if (options.oneofs)
                            object.head = "live";
                    }
                    if (message.anonymousLabel != null && message.hasOwnProperty("anonymousLabel")) {
                        object.anonymousLabel = message.anonymousLabel;
                        if (options.oneofs)
                            object.head = "anonymousLabel";
                    }
                    return object;
                };

                BamlTyEnum.prototype.toJSON = function toJSON() {
                    return this.constructor.toObject(this, $protobuf.util.toJSONOptions);
                };

                BamlTyEnum.getTypeUrl = function getTypeUrl(typeUrlPrefix) {
                    if (typeUrlPrefix === undefined) {
                        typeUrlPrefix = "type.googleapis.com";
                    }
                    return typeUrlPrefix + "/baml_bridge.cffi.v1.BamlTyEnum";
                };

                return BamlTyEnum;
            })();

            v1.BamlTyList = (function() {

                function BamlTyList(properties) {
                    if (properties)
                        for (let keys = Object.keys(properties), i = 0; i < keys.length; ++i)
                            if (properties[keys[i]] != null && keys[i] !== "__proto__")
                                this[keys[i]] = properties[keys[i]];
                }

                BamlTyList.prototype.item = null;

                BamlTyList.create = function create(properties) {
                    return new BamlTyList(properties);
                };

                BamlTyList.encode = function encode(message, writer, q) {
                    if (!writer)
                        writer = $Writer.create();
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    if (message.item != null && Object.hasOwnProperty.call(message, "item"))
                        $root.baml_bridge.cffi.v1.BamlTy.encode(message.item, writer.uint32(10).fork(), q + 1).ldelim();
                    return writer;
                };

                BamlTyList.encodeDelimited = function encodeDelimited(message, writer) {
                    return this.encode(message, writer && writer.len ? writer.fork() : writer).ldelim();
                };

                BamlTyList.decode = function decode(reader, length, error, long) {
                    if (!(reader instanceof $Reader))
                        reader = $Reader.create(reader);
                    if (long === undefined)
                        long = 0;
                    if (long > $Reader.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let end = length === undefined ? reader.len : reader.pos + length, message = new $root.baml_bridge.cffi.v1.BamlTyList();
                    while (reader.pos < end) {
                        let tag = reader.uint32();
                        if (tag === error)
                            break;
                        switch (tag >>> 3) {
                        case 1: {
                                message.item = $root.baml_bridge.cffi.v1.BamlTy.decode(reader, reader.uint32(), undefined, long + 1);
                                break;
                            }
                        default:
                            reader.skipType(tag & 7, long);
                            break;
                        }
                    }
                    return message;
                };

                BamlTyList.decodeDelimited = function decodeDelimited(reader) {
                    if (!(reader instanceof $Reader))
                        reader = new $Reader(reader);
                    return this.decode(reader, reader.uint32());
                };

                BamlTyList.verify = function verify(message, long) {
                    if (typeof message !== "object" || message === null)
                        return "object expected";
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        return "maximum nesting depth exceeded";
                    if (message.item != null && message.hasOwnProperty("item")) {
                        let error = $root.baml_bridge.cffi.v1.BamlTy.verify(message.item, long + 1);
                        if (error)
                            return "item." + error;
                    }
                    return null;
                };

                BamlTyList.fromObject = function fromObject(object, long) {
                    if (object instanceof $root.baml_bridge.cffi.v1.BamlTyList)
                        return object;
                    if (!$util.isObject(object))
                        throw TypeError(".baml_bridge.cffi.v1.BamlTyList: object expected");
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let message = new $root.baml_bridge.cffi.v1.BamlTyList();
                    if (object.item != null) {
                        if (!$util.isObject(object.item))
                            throw TypeError(".baml_bridge.cffi.v1.BamlTyList.item: object expected");
                        message.item = $root.baml_bridge.cffi.v1.BamlTy.fromObject(object.item, long + 1);
                    }
                    return message;
                };

                BamlTyList.toObject = function toObject(message, options, q) {
                    if (!options)
                        options = {};
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    let object = {};
                    if (options.defaults)
                        object.item = null;
                    if (message.item != null && message.hasOwnProperty("item"))
                        object.item = $root.baml_bridge.cffi.v1.BamlTy.toObject(message.item, options, q + 1);
                    return object;
                };

                BamlTyList.prototype.toJSON = function toJSON() {
                    return this.constructor.toObject(this, $protobuf.util.toJSONOptions);
                };

                BamlTyList.getTypeUrl = function getTypeUrl(typeUrlPrefix) {
                    if (typeUrlPrefix === undefined) {
                        typeUrlPrefix = "type.googleapis.com";
                    }
                    return typeUrlPrefix + "/baml_bridge.cffi.v1.BamlTyList";
                };

                return BamlTyList;
            })();

            v1.BamlTyMap = (function() {

                function BamlTyMap(properties) {
                    if (properties)
                        for (let keys = Object.keys(properties), i = 0; i < keys.length; ++i)
                            if (properties[keys[i]] != null && keys[i] !== "__proto__")
                                this[keys[i]] = properties[keys[i]];
                }

                BamlTyMap.prototype.key = null;

                BamlTyMap.prototype.value = null;

                BamlTyMap.create = function create(properties) {
                    return new BamlTyMap(properties);
                };

                BamlTyMap.encode = function encode(message, writer, q) {
                    if (!writer)
                        writer = $Writer.create();
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    if (message.key != null && Object.hasOwnProperty.call(message, "key"))
                        $root.baml_bridge.cffi.v1.BamlTy.encode(message.key, writer.uint32(10).fork(), q + 1).ldelim();
                    if (message.value != null && Object.hasOwnProperty.call(message, "value"))
                        $root.baml_bridge.cffi.v1.BamlTy.encode(message.value, writer.uint32(18).fork(), q + 1).ldelim();
                    return writer;
                };

                BamlTyMap.encodeDelimited = function encodeDelimited(message, writer) {
                    return this.encode(message, writer && writer.len ? writer.fork() : writer).ldelim();
                };

                BamlTyMap.decode = function decode(reader, length, error, long) {
                    if (!(reader instanceof $Reader))
                        reader = $Reader.create(reader);
                    if (long === undefined)
                        long = 0;
                    if (long > $Reader.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let end = length === undefined ? reader.len : reader.pos + length, message = new $root.baml_bridge.cffi.v1.BamlTyMap();
                    while (reader.pos < end) {
                        let tag = reader.uint32();
                        if (tag === error)
                            break;
                        switch (tag >>> 3) {
                        case 1: {
                                message.key = $root.baml_bridge.cffi.v1.BamlTy.decode(reader, reader.uint32(), undefined, long + 1);
                                break;
                            }
                        case 2: {
                                message.value = $root.baml_bridge.cffi.v1.BamlTy.decode(reader, reader.uint32(), undefined, long + 1);
                                break;
                            }
                        default:
                            reader.skipType(tag & 7, long);
                            break;
                        }
                    }
                    return message;
                };

                BamlTyMap.decodeDelimited = function decodeDelimited(reader) {
                    if (!(reader instanceof $Reader))
                        reader = new $Reader(reader);
                    return this.decode(reader, reader.uint32());
                };

                BamlTyMap.verify = function verify(message, long) {
                    if (typeof message !== "object" || message === null)
                        return "object expected";
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        return "maximum nesting depth exceeded";
                    if (message.key != null && message.hasOwnProperty("key")) {
                        let error = $root.baml_bridge.cffi.v1.BamlTy.verify(message.key, long + 1);
                        if (error)
                            return "key." + error;
                    }
                    if (message.value != null && message.hasOwnProperty("value")) {
                        let error = $root.baml_bridge.cffi.v1.BamlTy.verify(message.value, long + 1);
                        if (error)
                            return "value." + error;
                    }
                    return null;
                };

                BamlTyMap.fromObject = function fromObject(object, long) {
                    if (object instanceof $root.baml_bridge.cffi.v1.BamlTyMap)
                        return object;
                    if (!$util.isObject(object))
                        throw TypeError(".baml_bridge.cffi.v1.BamlTyMap: object expected");
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let message = new $root.baml_bridge.cffi.v1.BamlTyMap();
                    if (object.key != null) {
                        if (!$util.isObject(object.key))
                            throw TypeError(".baml_bridge.cffi.v1.BamlTyMap.key: object expected");
                        message.key = $root.baml_bridge.cffi.v1.BamlTy.fromObject(object.key, long + 1);
                    }
                    if (object.value != null) {
                        if (!$util.isObject(object.value))
                            throw TypeError(".baml_bridge.cffi.v1.BamlTyMap.value: object expected");
                        message.value = $root.baml_bridge.cffi.v1.BamlTy.fromObject(object.value, long + 1);
                    }
                    return message;
                };

                BamlTyMap.toObject = function toObject(message, options, q) {
                    if (!options)
                        options = {};
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    let object = {};
                    if (options.defaults) {
                        object.key = null;
                        object.value = null;
                    }
                    if (message.key != null && message.hasOwnProperty("key"))
                        object.key = $root.baml_bridge.cffi.v1.BamlTy.toObject(message.key, options, q + 1);
                    if (message.value != null && message.hasOwnProperty("value"))
                        object.value = $root.baml_bridge.cffi.v1.BamlTy.toObject(message.value, options, q + 1);
                    return object;
                };

                BamlTyMap.prototype.toJSON = function toJSON() {
                    return this.constructor.toObject(this, $protobuf.util.toJSONOptions);
                };

                BamlTyMap.getTypeUrl = function getTypeUrl(typeUrlPrefix) {
                    if (typeUrlPrefix === undefined) {
                        typeUrlPrefix = "type.googleapis.com";
                    }
                    return typeUrlPrefix + "/baml_bridge.cffi.v1.BamlTyMap";
                };

                return BamlTyMap;
            })();

            v1.BamlTyOptional = (function() {

                function BamlTyOptional(properties) {
                    if (properties)
                        for (let keys = Object.keys(properties), i = 0; i < keys.length; ++i)
                            if (properties[keys[i]] != null && keys[i] !== "__proto__")
                                this[keys[i]] = properties[keys[i]];
                }

                BamlTyOptional.prototype.inner = null;

                BamlTyOptional.create = function create(properties) {
                    return new BamlTyOptional(properties);
                };

                BamlTyOptional.encode = function encode(message, writer, q) {
                    if (!writer)
                        writer = $Writer.create();
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    if (message.inner != null && Object.hasOwnProperty.call(message, "inner"))
                        $root.baml_bridge.cffi.v1.BamlTy.encode(message.inner, writer.uint32(10).fork(), q + 1).ldelim();
                    return writer;
                };

                BamlTyOptional.encodeDelimited = function encodeDelimited(message, writer) {
                    return this.encode(message, writer && writer.len ? writer.fork() : writer).ldelim();
                };

                BamlTyOptional.decode = function decode(reader, length, error, long) {
                    if (!(reader instanceof $Reader))
                        reader = $Reader.create(reader);
                    if (long === undefined)
                        long = 0;
                    if (long > $Reader.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let end = length === undefined ? reader.len : reader.pos + length, message = new $root.baml_bridge.cffi.v1.BamlTyOptional();
                    while (reader.pos < end) {
                        let tag = reader.uint32();
                        if (tag === error)
                            break;
                        switch (tag >>> 3) {
                        case 1: {
                                message.inner = $root.baml_bridge.cffi.v1.BamlTy.decode(reader, reader.uint32(), undefined, long + 1);
                                break;
                            }
                        default:
                            reader.skipType(tag & 7, long);
                            break;
                        }
                    }
                    return message;
                };

                BamlTyOptional.decodeDelimited = function decodeDelimited(reader) {
                    if (!(reader instanceof $Reader))
                        reader = new $Reader(reader);
                    return this.decode(reader, reader.uint32());
                };

                BamlTyOptional.verify = function verify(message, long) {
                    if (typeof message !== "object" || message === null)
                        return "object expected";
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        return "maximum nesting depth exceeded";
                    if (message.inner != null && message.hasOwnProperty("inner")) {
                        let error = $root.baml_bridge.cffi.v1.BamlTy.verify(message.inner, long + 1);
                        if (error)
                            return "inner." + error;
                    }
                    return null;
                };

                BamlTyOptional.fromObject = function fromObject(object, long) {
                    if (object instanceof $root.baml_bridge.cffi.v1.BamlTyOptional)
                        return object;
                    if (!$util.isObject(object))
                        throw TypeError(".baml_bridge.cffi.v1.BamlTyOptional: object expected");
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let message = new $root.baml_bridge.cffi.v1.BamlTyOptional();
                    if (object.inner != null) {
                        if (!$util.isObject(object.inner))
                            throw TypeError(".baml_bridge.cffi.v1.BamlTyOptional.inner: object expected");
                        message.inner = $root.baml_bridge.cffi.v1.BamlTy.fromObject(object.inner, long + 1);
                    }
                    return message;
                };

                BamlTyOptional.toObject = function toObject(message, options, q) {
                    if (!options)
                        options = {};
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    let object = {};
                    if (options.defaults)
                        object.inner = null;
                    if (message.inner != null && message.hasOwnProperty("inner"))
                        object.inner = $root.baml_bridge.cffi.v1.BamlTy.toObject(message.inner, options, q + 1);
                    return object;
                };

                BamlTyOptional.prototype.toJSON = function toJSON() {
                    return this.constructor.toObject(this, $protobuf.util.toJSONOptions);
                };

                BamlTyOptional.getTypeUrl = function getTypeUrl(typeUrlPrefix) {
                    if (typeUrlPrefix === undefined) {
                        typeUrlPrefix = "type.googleapis.com";
                    }
                    return typeUrlPrefix + "/baml_bridge.cffi.v1.BamlTyOptional";
                };

                return BamlTyOptional;
            })();

            v1.BamlTyUnion = (function() {

                function BamlTyUnion(properties) {
                    this.options = [];
                    if (properties)
                        for (let keys = Object.keys(properties), i = 0; i < keys.length; ++i)
                            if (properties[keys[i]] != null && keys[i] !== "__proto__")
                                this[keys[i]] = properties[keys[i]];
                }

                BamlTyUnion.prototype.options = $util.emptyArray;

                BamlTyUnion.create = function create(properties) {
                    return new BamlTyUnion(properties);
                };

                BamlTyUnion.encode = function encode(message, writer, q) {
                    if (!writer)
                        writer = $Writer.create();
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    if (message.options != null && message.options.length)
                        for (let i = 0; i < message.options.length; ++i)
                            $root.baml_bridge.cffi.v1.BamlTy.encode(message.options[i], writer.uint32(10).fork(), q + 1).ldelim();
                    return writer;
                };

                BamlTyUnion.encodeDelimited = function encodeDelimited(message, writer) {
                    return this.encode(message, writer && writer.len ? writer.fork() : writer).ldelim();
                };

                BamlTyUnion.decode = function decode(reader, length, error, long) {
                    if (!(reader instanceof $Reader))
                        reader = $Reader.create(reader);
                    if (long === undefined)
                        long = 0;
                    if (long > $Reader.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let end = length === undefined ? reader.len : reader.pos + length, message = new $root.baml_bridge.cffi.v1.BamlTyUnion();
                    while (reader.pos < end) {
                        let tag = reader.uint32();
                        if (tag === error)
                            break;
                        switch (tag >>> 3) {
                        case 1: {
                                if (!(message.options && message.options.length))
                                    message.options = [];
                                message.options.push($root.baml_bridge.cffi.v1.BamlTy.decode(reader, reader.uint32(), undefined, long + 1));
                                break;
                            }
                        default:
                            reader.skipType(tag & 7, long);
                            break;
                        }
                    }
                    return message;
                };

                BamlTyUnion.decodeDelimited = function decodeDelimited(reader) {
                    if (!(reader instanceof $Reader))
                        reader = new $Reader(reader);
                    return this.decode(reader, reader.uint32());
                };

                BamlTyUnion.verify = function verify(message, long) {
                    if (typeof message !== "object" || message === null)
                        return "object expected";
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        return "maximum nesting depth exceeded";
                    if (message.options != null && message.hasOwnProperty("options")) {
                        if (!Array.isArray(message.options))
                            return "options: array expected";
                        for (let i = 0; i < message.options.length; ++i) {
                            let error = $root.baml_bridge.cffi.v1.BamlTy.verify(message.options[i], long + 1);
                            if (error)
                                return "options." + error;
                        }
                    }
                    return null;
                };

                BamlTyUnion.fromObject = function fromObject(object, long) {
                    if (object instanceof $root.baml_bridge.cffi.v1.BamlTyUnion)
                        return object;
                    if (!$util.isObject(object))
                        throw TypeError(".baml_bridge.cffi.v1.BamlTyUnion: object expected");
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let message = new $root.baml_bridge.cffi.v1.BamlTyUnion();
                    if (object.options) {
                        if (!Array.isArray(object.options))
                            throw TypeError(".baml_bridge.cffi.v1.BamlTyUnion.options: array expected");
                        message.options = [];
                        for (let i = 0; i < object.options.length; ++i) {
                            if (!$util.isObject(object.options[i]))
                                throw TypeError(".baml_bridge.cffi.v1.BamlTyUnion.options: object expected");
                            message.options[i] = $root.baml_bridge.cffi.v1.BamlTy.fromObject(object.options[i], long + 1);
                        }
                    }
                    return message;
                };

                BamlTyUnion.toObject = function toObject(message, options, q) {
                    if (!options)
                        options = {};
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    let object = {};
                    if (options.arrays || options.defaults)
                        object.options = [];
                    if (message.options && message.options.length) {
                        object.options = [];
                        for (let j = 0; j < message.options.length; ++j)
                            object.options[j] = $root.baml_bridge.cffi.v1.BamlTy.toObject(message.options[j], options, q + 1);
                    }
                    return object;
                };

                BamlTyUnion.prototype.toJSON = function toJSON() {
                    return this.constructor.toObject(this, $protobuf.util.toJSONOptions);
                };

                BamlTyUnion.getTypeUrl = function getTypeUrl(typeUrlPrefix) {
                    if (typeUrlPrefix === undefined) {
                        typeUrlPrefix = "type.googleapis.com";
                    }
                    return typeUrlPrefix + "/baml_bridge.cffi.v1.BamlTyUnion";
                };

                return BamlTyUnion;
            })();

            v1.BamlTyTuple = (function() {

                function BamlTyTuple(properties) {
                    this.items = [];
                    if (properties)
                        for (let keys = Object.keys(properties), i = 0; i < keys.length; ++i)
                            if (properties[keys[i]] != null && keys[i] !== "__proto__")
                                this[keys[i]] = properties[keys[i]];
                }

                BamlTyTuple.prototype.items = $util.emptyArray;

                BamlTyTuple.create = function create(properties) {
                    return new BamlTyTuple(properties);
                };

                BamlTyTuple.encode = function encode(message, writer, q) {
                    if (!writer)
                        writer = $Writer.create();
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    if (message.items != null && message.items.length)
                        for (let i = 0; i < message.items.length; ++i)
                            $root.baml_bridge.cffi.v1.BamlTy.encode(message.items[i], writer.uint32(10).fork(), q + 1).ldelim();
                    return writer;
                };

                BamlTyTuple.encodeDelimited = function encodeDelimited(message, writer) {
                    return this.encode(message, writer && writer.len ? writer.fork() : writer).ldelim();
                };

                BamlTyTuple.decode = function decode(reader, length, error, long) {
                    if (!(reader instanceof $Reader))
                        reader = $Reader.create(reader);
                    if (long === undefined)
                        long = 0;
                    if (long > $Reader.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let end = length === undefined ? reader.len : reader.pos + length, message = new $root.baml_bridge.cffi.v1.BamlTyTuple();
                    while (reader.pos < end) {
                        let tag = reader.uint32();
                        if (tag === error)
                            break;
                        switch (tag >>> 3) {
                        case 1: {
                                if (!(message.items && message.items.length))
                                    message.items = [];
                                message.items.push($root.baml_bridge.cffi.v1.BamlTy.decode(reader, reader.uint32(), undefined, long + 1));
                                break;
                            }
                        default:
                            reader.skipType(tag & 7, long);
                            break;
                        }
                    }
                    return message;
                };

                BamlTyTuple.decodeDelimited = function decodeDelimited(reader) {
                    if (!(reader instanceof $Reader))
                        reader = new $Reader(reader);
                    return this.decode(reader, reader.uint32());
                };

                BamlTyTuple.verify = function verify(message, long) {
                    if (typeof message !== "object" || message === null)
                        return "object expected";
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        return "maximum nesting depth exceeded";
                    if (message.items != null && message.hasOwnProperty("items")) {
                        if (!Array.isArray(message.items))
                            return "items: array expected";
                        for (let i = 0; i < message.items.length; ++i) {
                            let error = $root.baml_bridge.cffi.v1.BamlTy.verify(message.items[i], long + 1);
                            if (error)
                                return "items." + error;
                        }
                    }
                    return null;
                };

                BamlTyTuple.fromObject = function fromObject(object, long) {
                    if (object instanceof $root.baml_bridge.cffi.v1.BamlTyTuple)
                        return object;
                    if (!$util.isObject(object))
                        throw TypeError(".baml_bridge.cffi.v1.BamlTyTuple: object expected");
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let message = new $root.baml_bridge.cffi.v1.BamlTyTuple();
                    if (object.items) {
                        if (!Array.isArray(object.items))
                            throw TypeError(".baml_bridge.cffi.v1.BamlTyTuple.items: array expected");
                        message.items = [];
                        for (let i = 0; i < object.items.length; ++i) {
                            if (!$util.isObject(object.items[i]))
                                throw TypeError(".baml_bridge.cffi.v1.BamlTyTuple.items: object expected");
                            message.items[i] = $root.baml_bridge.cffi.v1.BamlTy.fromObject(object.items[i], long + 1);
                        }
                    }
                    return message;
                };

                BamlTyTuple.toObject = function toObject(message, options, q) {
                    if (!options)
                        options = {};
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    let object = {};
                    if (options.arrays || options.defaults)
                        object.items = [];
                    if (message.items && message.items.length) {
                        object.items = [];
                        for (let j = 0; j < message.items.length; ++j)
                            object.items[j] = $root.baml_bridge.cffi.v1.BamlTy.toObject(message.items[j], options, q + 1);
                    }
                    return object;
                };

                BamlTyTuple.prototype.toJSON = function toJSON() {
                    return this.constructor.toObject(this, $protobuf.util.toJSONOptions);
                };

                BamlTyTuple.getTypeUrl = function getTypeUrl(typeUrlPrefix) {
                    if (typeUrlPrefix === undefined) {
                        typeUrlPrefix = "type.googleapis.com";
                    }
                    return typeUrlPrefix + "/baml_bridge.cffi.v1.BamlTyTuple";
                };

                return BamlTyTuple;
            })();

            v1.BamlTyUnknown = (function() {

                function BamlTyUnknown(properties) {
                    if (properties)
                        for (let keys = Object.keys(properties), i = 0; i < keys.length; ++i)
                            if (properties[keys[i]] != null && keys[i] !== "__proto__")
                                this[keys[i]] = properties[keys[i]];
                }

                BamlTyUnknown.create = function create(properties) {
                    return new BamlTyUnknown(properties);
                };

                BamlTyUnknown.encode = function encode(message, writer, q) {
                    if (!writer)
                        writer = $Writer.create();
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    return writer;
                };

                BamlTyUnknown.encodeDelimited = function encodeDelimited(message, writer) {
                    return this.encode(message, writer && writer.len ? writer.fork() : writer).ldelim();
                };

                BamlTyUnknown.decode = function decode(reader, length, error, long) {
                    if (!(reader instanceof $Reader))
                        reader = $Reader.create(reader);
                    if (long === undefined)
                        long = 0;
                    if (long > $Reader.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let end = length === undefined ? reader.len : reader.pos + length, message = new $root.baml_bridge.cffi.v1.BamlTyUnknown();
                    while (reader.pos < end) {
                        let tag = reader.uint32();
                        if (tag === error)
                            break;
                        switch (tag >>> 3) {
                        default:
                            reader.skipType(tag & 7, long);
                            break;
                        }
                    }
                    return message;
                };

                BamlTyUnknown.decodeDelimited = function decodeDelimited(reader) {
                    if (!(reader instanceof $Reader))
                        reader = new $Reader(reader);
                    return this.decode(reader, reader.uint32());
                };

                BamlTyUnknown.verify = function verify(message, long) {
                    if (typeof message !== "object" || message === null)
                        return "object expected";
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        return "maximum nesting depth exceeded";
                    return null;
                };

                BamlTyUnknown.fromObject = function fromObject(object, long) {
                    if (object instanceof $root.baml_bridge.cffi.v1.BamlTyUnknown)
                        return object;
                    if (!$util.isObject(object))
                        throw TypeError(".baml_bridge.cffi.v1.BamlTyUnknown: object expected");
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    return new $root.baml_bridge.cffi.v1.BamlTyUnknown();
                };

                BamlTyUnknown.toObject = function toObject() {
                    return {};
                };

                BamlTyUnknown.prototype.toJSON = function toJSON() {
                    return this.constructor.toObject(this, $protobuf.util.toJSONOptions);
                };

                BamlTyUnknown.getTypeUrl = function getTypeUrl(typeUrlPrefix) {
                    if (typeUrlPrefix === undefined) {
                        typeUrlPrefix = "type.googleapis.com";
                    }
                    return typeUrlPrefix + "/baml_bridge.cffi.v1.BamlTyUnknown";
                };

                return BamlTyUnknown;
            })();

            v1.BamlTyLiteral = (function() {

                function BamlTyLiteral(properties) {
                    if (properties)
                        for (let keys = Object.keys(properties), i = 0; i < keys.length; ++i)
                            if (properties[keys[i]] != null && keys[i] !== "__proto__")
                                this[keys[i]] = properties[keys[i]];
                }

                BamlTyLiteral.prototype.stringValue = null;

                BamlTyLiteral.prototype.intValue = null;

                BamlTyLiteral.prototype.boolValue = null;

                BamlTyLiteral.prototype.bigintValue = null;

                BamlTyLiteral.prototype.floatValue = null;

                let $oneOfFields;

                Object.defineProperty(BamlTyLiteral.prototype, "literal", {
                    get: $util.oneOfGetter($oneOfFields = ["stringValue", "intValue", "boolValue", "bigintValue", "floatValue"]),
                    set: $util.oneOfSetter($oneOfFields)
                });

                BamlTyLiteral.create = function create(properties) {
                    return new BamlTyLiteral(properties);
                };

                BamlTyLiteral.encode = function encode(message, writer, q) {
                    if (!writer)
                        writer = $Writer.create();
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    if (message.stringValue != null && Object.hasOwnProperty.call(message, "stringValue"))
                        writer.uint32(10).string(message.stringValue);
                    if (message.intValue != null && Object.hasOwnProperty.call(message, "intValue"))
                        writer.uint32(16).int64(message.intValue);
                    if (message.boolValue != null && Object.hasOwnProperty.call(message, "boolValue"))
                        writer.uint32(24).bool(message.boolValue);
                    if (message.bigintValue != null && Object.hasOwnProperty.call(message, "bigintValue"))
                        writer.uint32(34).string(message.bigintValue);
                    if (message.floatValue != null && Object.hasOwnProperty.call(message, "floatValue"))
                        writer.uint32(42).string(message.floatValue);
                    return writer;
                };

                BamlTyLiteral.encodeDelimited = function encodeDelimited(message, writer) {
                    return this.encode(message, writer && writer.len ? writer.fork() : writer).ldelim();
                };

                BamlTyLiteral.decode = function decode(reader, length, error, long) {
                    if (!(reader instanceof $Reader))
                        reader = $Reader.create(reader);
                    if (long === undefined)
                        long = 0;
                    if (long > $Reader.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let end = length === undefined ? reader.len : reader.pos + length, message = new $root.baml_bridge.cffi.v1.BamlTyLiteral();
                    while (reader.pos < end) {
                        let tag = reader.uint32();
                        if (tag === error)
                            break;
                        switch (tag >>> 3) {
                        case 1: {
                                message.stringValue = reader.string();
                                break;
                            }
                        case 2: {
                                message.intValue = reader.int64();
                                break;
                            }
                        case 3: {
                                message.boolValue = reader.bool();
                                break;
                            }
                        case 4: {
                                message.bigintValue = reader.string();
                                break;
                            }
                        case 5: {
                                message.floatValue = reader.string();
                                break;
                            }
                        default:
                            reader.skipType(tag & 7, long);
                            break;
                        }
                    }
                    return message;
                };

                BamlTyLiteral.decodeDelimited = function decodeDelimited(reader) {
                    if (!(reader instanceof $Reader))
                        reader = new $Reader(reader);
                    return this.decode(reader, reader.uint32());
                };

                BamlTyLiteral.verify = function verify(message, long) {
                    if (typeof message !== "object" || message === null)
                        return "object expected";
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        return "maximum nesting depth exceeded";
                    let properties = {};
                    if (message.stringValue != null && message.hasOwnProperty("stringValue")) {
                        properties.literal = 1;
                        if (!$util.isString(message.stringValue))
                            return "stringValue: string expected";
                    }
                    if (message.intValue != null && message.hasOwnProperty("intValue")) {
                        if (properties.literal === 1)
                            return "literal: multiple values";
                        properties.literal = 1;
                        if (!$util.isInteger(message.intValue) && !(message.intValue && $util.isInteger(message.intValue.low) && $util.isInteger(message.intValue.high)))
                            return "intValue: integer|Long expected";
                    }
                    if (message.boolValue != null && message.hasOwnProperty("boolValue")) {
                        if (properties.literal === 1)
                            return "literal: multiple values";
                        properties.literal = 1;
                        if (typeof message.boolValue !== "boolean")
                            return "boolValue: boolean expected";
                    }
                    if (message.bigintValue != null && message.hasOwnProperty("bigintValue")) {
                        if (properties.literal === 1)
                            return "literal: multiple values";
                        properties.literal = 1;
                        if (!$util.isString(message.bigintValue))
                            return "bigintValue: string expected";
                    }
                    if (message.floatValue != null && message.hasOwnProperty("floatValue")) {
                        if (properties.literal === 1)
                            return "literal: multiple values";
                        properties.literal = 1;
                        if (!$util.isString(message.floatValue))
                            return "floatValue: string expected";
                    }
                    return null;
                };

                BamlTyLiteral.fromObject = function fromObject(object, long) {
                    if (object instanceof $root.baml_bridge.cffi.v1.BamlTyLiteral)
                        return object;
                    if (!$util.isObject(object))
                        throw TypeError(".baml_bridge.cffi.v1.BamlTyLiteral: object expected");
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let message = new $root.baml_bridge.cffi.v1.BamlTyLiteral();
                    if (object.stringValue != null)
                        message.stringValue = String(object.stringValue);
                    if (object.intValue != null)
                        if ($util.Long)
                            message.intValue = $util.Long.fromValue(object.intValue, false);
                        else if (typeof object.intValue === "string")
                            message.intValue = parseInt(object.intValue, 10);
                        else if (typeof object.intValue === "number")
                            message.intValue = object.intValue;
                        else if (typeof object.intValue === "object")
                            message.intValue = new $util.LongBits(object.intValue.low >>> 0, object.intValue.high >>> 0).toNumber();
                    if (object.boolValue != null)
                        message.boolValue = Boolean(object.boolValue);
                    if (object.bigintValue != null)
                        message.bigintValue = String(object.bigintValue);
                    if (object.floatValue != null)
                        message.floatValue = String(object.floatValue);
                    return message;
                };

                BamlTyLiteral.toObject = function toObject(message, options, q) {
                    if (!options)
                        options = {};
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    let object = {};
                    if (message.stringValue != null && message.hasOwnProperty("stringValue")) {
                        object.stringValue = message.stringValue;
                        if (options.oneofs)
                            object.literal = "stringValue";
                    }
                    if (message.intValue != null && message.hasOwnProperty("intValue")) {
                        if (typeof BigInt !== "undefined" && options.longs === BigInt)
                            object.intValue = typeof message.intValue === "number" ? BigInt(message.intValue) : $util.Long.fromBits(message.intValue.low >>> 0, message.intValue.high >>> 0, false).toBigInt();
                        else if (typeof message.intValue === "number")
                            object.intValue = options.longs === String ? String(message.intValue) : message.intValue;
                        else
                            object.intValue = options.longs === String ? $util.Long.prototype.toString.call(message.intValue) : options.longs === Number ? new $util.LongBits(message.intValue.low >>> 0, message.intValue.high >>> 0).toNumber() : message.intValue;
                        if (options.oneofs)
                            object.literal = "intValue";
                    }
                    if (message.boolValue != null && message.hasOwnProperty("boolValue")) {
                        object.boolValue = message.boolValue;
                        if (options.oneofs)
                            object.literal = "boolValue";
                    }
                    if (message.bigintValue != null && message.hasOwnProperty("bigintValue")) {
                        object.bigintValue = message.bigintValue;
                        if (options.oneofs)
                            object.literal = "bigintValue";
                    }
                    if (message.floatValue != null && message.hasOwnProperty("floatValue")) {
                        object.floatValue = message.floatValue;
                        if (options.oneofs)
                            object.literal = "floatValue";
                    }
                    return object;
                };

                BamlTyLiteral.prototype.toJSON = function toJSON() {
                    return this.constructor.toObject(this, $protobuf.util.toJSONOptions);
                };

                BamlTyLiteral.getTypeUrl = function getTypeUrl(typeUrlPrefix) {
                    if (typeUrlPrefix === undefined) {
                        typeUrlPrefix = "type.googleapis.com";
                    }
                    return typeUrlPrefix + "/baml_bridge.cffi.v1.BamlTyLiteral";
                };

                return BamlTyLiteral;
            })();

            v1.BamlTyMediaKind = (function() {
                const valuesById = {}, values = Object.create(valuesById);
                values[valuesById[0] = "BAML_TY_MEDIA_KIND_UNSPECIFIED"] = 0;
                values[valuesById[1] = "BAML_TY_MEDIA_KIND_IMAGE"] = 1;
                values[valuesById[2] = "BAML_TY_MEDIA_KIND_AUDIO"] = 2;
                values[valuesById[3] = "BAML_TY_MEDIA_KIND_VIDEO"] = 3;
                values[valuesById[4] = "BAML_TY_MEDIA_KIND_PDF"] = 4;
                values[valuesById[5] = "BAML_TY_MEDIA_KIND_GENERIC"] = 5;
                return values;
            })();

            v1.BamlTyMedia = (function() {

                function BamlTyMedia(properties) {
                    if (properties)
                        for (let keys = Object.keys(properties), i = 0; i < keys.length; ++i)
                            if (properties[keys[i]] != null && keys[i] !== "__proto__")
                                this[keys[i]] = properties[keys[i]];
                }

                BamlTyMedia.prototype.kind = 0;

                BamlTyMedia.create = function create(properties) {
                    return new BamlTyMedia(properties);
                };

                BamlTyMedia.encode = function encode(message, writer, q) {
                    if (!writer)
                        writer = $Writer.create();
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    if (message.kind != null && Object.hasOwnProperty.call(message, "kind"))
                        writer.uint32(8).int32(message.kind);
                    return writer;
                };

                BamlTyMedia.encodeDelimited = function encodeDelimited(message, writer) {
                    return this.encode(message, writer && writer.len ? writer.fork() : writer).ldelim();
                };

                BamlTyMedia.decode = function decode(reader, length, error, long) {
                    if (!(reader instanceof $Reader))
                        reader = $Reader.create(reader);
                    if (long === undefined)
                        long = 0;
                    if (long > $Reader.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let end = length === undefined ? reader.len : reader.pos + length, message = new $root.baml_bridge.cffi.v1.BamlTyMedia();
                    while (reader.pos < end) {
                        let tag = reader.uint32();
                        if (tag === error)
                            break;
                        switch (tag >>> 3) {
                        case 1: {
                                message.kind = reader.int32();
                                break;
                            }
                        default:
                            reader.skipType(tag & 7, long);
                            break;
                        }
                    }
                    return message;
                };

                BamlTyMedia.decodeDelimited = function decodeDelimited(reader) {
                    if (!(reader instanceof $Reader))
                        reader = new $Reader(reader);
                    return this.decode(reader, reader.uint32());
                };

                BamlTyMedia.verify = function verify(message, long) {
                    if (typeof message !== "object" || message === null)
                        return "object expected";
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        return "maximum nesting depth exceeded";
                    if (message.kind != null && message.hasOwnProperty("kind"))
                        switch (message.kind) {
                        default:
                            return "kind: enum value expected";
                        case 0:
                        case 1:
                        case 2:
                        case 3:
                        case 4:
                        case 5:
                            break;
                        }
                    return null;
                };

                BamlTyMedia.fromObject = function fromObject(object, long) {
                    if (object instanceof $root.baml_bridge.cffi.v1.BamlTyMedia)
                        return object;
                    if (!$util.isObject(object))
                        throw TypeError(".baml_bridge.cffi.v1.BamlTyMedia: object expected");
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let message = new $root.baml_bridge.cffi.v1.BamlTyMedia();
                    switch (object.kind) {
                    default:
                        if (typeof object.kind === "number") {
                            message.kind = object.kind;
                            break;
                        }
                        break;
                    case "BAML_TY_MEDIA_KIND_UNSPECIFIED":
                    case 0:
                        message.kind = 0;
                        break;
                    case "BAML_TY_MEDIA_KIND_IMAGE":
                    case 1:
                        message.kind = 1;
                        break;
                    case "BAML_TY_MEDIA_KIND_AUDIO":
                    case 2:
                        message.kind = 2;
                        break;
                    case "BAML_TY_MEDIA_KIND_VIDEO":
                    case 3:
                        message.kind = 3;
                        break;
                    case "BAML_TY_MEDIA_KIND_PDF":
                    case 4:
                        message.kind = 4;
                        break;
                    case "BAML_TY_MEDIA_KIND_GENERIC":
                    case 5:
                        message.kind = 5;
                        break;
                    }
                    return message;
                };

                BamlTyMedia.toObject = function toObject(message, options, q) {
                    if (!options)
                        options = {};
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    let object = {};
                    if (options.defaults)
                        object.kind = options.enums === String ? "BAML_TY_MEDIA_KIND_UNSPECIFIED" : 0;
                    if (message.kind != null && message.hasOwnProperty("kind"))
                        object.kind = options.enums === String ? $root.baml_bridge.cffi.v1.BamlTyMediaKind[message.kind] === undefined ? message.kind : $root.baml_bridge.cffi.v1.BamlTyMediaKind[message.kind] : message.kind;
                    return object;
                };

                BamlTyMedia.prototype.toJSON = function toJSON() {
                    return this.constructor.toObject(this, $protobuf.util.toJSONOptions);
                };

                BamlTyMedia.getTypeUrl = function getTypeUrl(typeUrlPrefix) {
                    if (typeUrlPrefix === undefined) {
                        typeUrlPrefix = "type.googleapis.com";
                    }
                    return typeUrlPrefix + "/baml_bridge.cffi.v1.BamlTyMedia";
                };

                return BamlTyMedia;
            })();

            v1.BamlTyInterface = (function() {

                function BamlTyInterface(properties) {
                    this.typeArgs = [];
                    this.bindings = [];
                    if (properties)
                        for (let keys = Object.keys(properties), i = 0; i < keys.length; ++i)
                            if (properties[keys[i]] != null && keys[i] !== "__proto__")
                                this[keys[i]] = properties[keys[i]];
                }

                BamlTyInterface.prototype.name = null;

                BamlTyInterface.prototype.live = null;

                BamlTyInterface.prototype.anonymousLabel = null;

                BamlTyInterface.prototype.typeArgs = $util.emptyArray;

                BamlTyInterface.prototype.bindings = $util.emptyArray;

                let $oneOfFields;

                Object.defineProperty(BamlTyInterface.prototype, "head", {
                    get: $util.oneOfGetter($oneOfFields = ["name", "live", "anonymousLabel"]),
                    set: $util.oneOfSetter($oneOfFields)
                });

                BamlTyInterface.create = function create(properties) {
                    return new BamlTyInterface(properties);
                };

                BamlTyInterface.encode = function encode(message, writer, q) {
                    if (!writer)
                        writer = $Writer.create();
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    if (message.name != null && Object.hasOwnProperty.call(message, "name"))
                        writer.uint32(10).string(message.name);
                    if (message.typeArgs != null && message.typeArgs.length)
                        for (let i = 0; i < message.typeArgs.length; ++i)
                            $root.baml_bridge.cffi.v1.BamlTy.encode(message.typeArgs[i], writer.uint32(18).fork(), q + 1).ldelim();
                    if (message.bindings != null && message.bindings.length)
                        for (let i = 0; i < message.bindings.length; ++i)
                            $root.baml_bridge.cffi.v1.BamlTyAssociatedBinding.encode(message.bindings[i], writer.uint32(26).fork(), q + 1).ldelim();
                    if (message.live != null && Object.hasOwnProperty.call(message, "live"))
                        writer.uint32(32).uint64(message.live);
                    if (message.anonymousLabel != null && Object.hasOwnProperty.call(message, "anonymousLabel"))
                        writer.uint32(42).string(message.anonymousLabel);
                    return writer;
                };

                BamlTyInterface.encodeDelimited = function encodeDelimited(message, writer) {
                    return this.encode(message, writer && writer.len ? writer.fork() : writer).ldelim();
                };

                BamlTyInterface.decode = function decode(reader, length, error, long) {
                    if (!(reader instanceof $Reader))
                        reader = $Reader.create(reader);
                    if (long === undefined)
                        long = 0;
                    if (long > $Reader.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let end = length === undefined ? reader.len : reader.pos + length, message = new $root.baml_bridge.cffi.v1.BamlTyInterface();
                    while (reader.pos < end) {
                        let tag = reader.uint32();
                        if (tag === error)
                            break;
                        switch (tag >>> 3) {
                        case 1: {
                                message.name = reader.string();
                                break;
                            }
                        case 4: {
                                message.live = reader.uint64();
                                break;
                            }
                        case 5: {
                                message.anonymousLabel = reader.string();
                                break;
                            }
                        case 2: {
                                if (!(message.typeArgs && message.typeArgs.length))
                                    message.typeArgs = [];
                                message.typeArgs.push($root.baml_bridge.cffi.v1.BamlTy.decode(reader, reader.uint32(), undefined, long + 1));
                                break;
                            }
                        case 3: {
                                if (!(message.bindings && message.bindings.length))
                                    message.bindings = [];
                                message.bindings.push($root.baml_bridge.cffi.v1.BamlTyAssociatedBinding.decode(reader, reader.uint32(), undefined, long + 1));
                                break;
                            }
                        default:
                            reader.skipType(tag & 7, long);
                            break;
                        }
                    }
                    return message;
                };

                BamlTyInterface.decodeDelimited = function decodeDelimited(reader) {
                    if (!(reader instanceof $Reader))
                        reader = new $Reader(reader);
                    return this.decode(reader, reader.uint32());
                };

                BamlTyInterface.verify = function verify(message, long) {
                    if (typeof message !== "object" || message === null)
                        return "object expected";
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        return "maximum nesting depth exceeded";
                    let properties = {};
                    if (message.name != null && message.hasOwnProperty("name")) {
                        properties.head = 1;
                        if (!$util.isString(message.name))
                            return "name: string expected";
                    }
                    if (message.live != null && message.hasOwnProperty("live")) {
                        if (properties.head === 1)
                            return "head: multiple values";
                        properties.head = 1;
                        if (!$util.isInteger(message.live) && !(message.live && $util.isInteger(message.live.low) && $util.isInteger(message.live.high)))
                            return "live: integer|Long expected";
                    }
                    if (message.anonymousLabel != null && message.hasOwnProperty("anonymousLabel")) {
                        if (properties.head === 1)
                            return "head: multiple values";
                        properties.head = 1;
                        if (!$util.isString(message.anonymousLabel))
                            return "anonymousLabel: string expected";
                    }
                    if (message.typeArgs != null && message.hasOwnProperty("typeArgs")) {
                        if (!Array.isArray(message.typeArgs))
                            return "typeArgs: array expected";
                        for (let i = 0; i < message.typeArgs.length; ++i) {
                            let error = $root.baml_bridge.cffi.v1.BamlTy.verify(message.typeArgs[i], long + 1);
                            if (error)
                                return "typeArgs." + error;
                        }
                    }
                    if (message.bindings != null && message.hasOwnProperty("bindings")) {
                        if (!Array.isArray(message.bindings))
                            return "bindings: array expected";
                        for (let i = 0; i < message.bindings.length; ++i) {
                            let error = $root.baml_bridge.cffi.v1.BamlTyAssociatedBinding.verify(message.bindings[i], long + 1);
                            if (error)
                                return "bindings." + error;
                        }
                    }
                    return null;
                };

                BamlTyInterface.fromObject = function fromObject(object, long) {
                    if (object instanceof $root.baml_bridge.cffi.v1.BamlTyInterface)
                        return object;
                    if (!$util.isObject(object))
                        throw TypeError(".baml_bridge.cffi.v1.BamlTyInterface: object expected");
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let message = new $root.baml_bridge.cffi.v1.BamlTyInterface();
                    if (object.name != null)
                        message.name = String(object.name);
                    if (object.live != null)
                        if ($util.Long)
                            message.live = $util.Long.fromValue(object.live, true);
                        else if (typeof object.live === "string")
                            message.live = parseInt(object.live, 10);
                        else if (typeof object.live === "number")
                            message.live = object.live;
                        else if (typeof object.live === "object")
                            message.live = new $util.LongBits(object.live.low >>> 0, object.live.high >>> 0).toNumber(true);
                    if (object.anonymousLabel != null)
                        message.anonymousLabel = String(object.anonymousLabel);
                    if (object.typeArgs) {
                        if (!Array.isArray(object.typeArgs))
                            throw TypeError(".baml_bridge.cffi.v1.BamlTyInterface.typeArgs: array expected");
                        message.typeArgs = [];
                        for (let i = 0; i < object.typeArgs.length; ++i) {
                            if (!$util.isObject(object.typeArgs[i]))
                                throw TypeError(".baml_bridge.cffi.v1.BamlTyInterface.typeArgs: object expected");
                            message.typeArgs[i] = $root.baml_bridge.cffi.v1.BamlTy.fromObject(object.typeArgs[i], long + 1);
                        }
                    }
                    if (object.bindings) {
                        if (!Array.isArray(object.bindings))
                            throw TypeError(".baml_bridge.cffi.v1.BamlTyInterface.bindings: array expected");
                        message.bindings = [];
                        for (let i = 0; i < object.bindings.length; ++i) {
                            if (!$util.isObject(object.bindings[i]))
                                throw TypeError(".baml_bridge.cffi.v1.BamlTyInterface.bindings: object expected");
                            message.bindings[i] = $root.baml_bridge.cffi.v1.BamlTyAssociatedBinding.fromObject(object.bindings[i], long + 1);
                        }
                    }
                    return message;
                };

                BamlTyInterface.toObject = function toObject(message, options, q) {
                    if (!options)
                        options = {};
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    let object = {};
                    if (options.arrays || options.defaults) {
                        object.typeArgs = [];
                        object.bindings = [];
                    }
                    if (message.name != null && message.hasOwnProperty("name")) {
                        object.name = message.name;
                        if (options.oneofs)
                            object.head = "name";
                    }
                    if (message.typeArgs && message.typeArgs.length) {
                        object.typeArgs = [];
                        for (let j = 0; j < message.typeArgs.length; ++j)
                            object.typeArgs[j] = $root.baml_bridge.cffi.v1.BamlTy.toObject(message.typeArgs[j], options, q + 1);
                    }
                    if (message.bindings && message.bindings.length) {
                        object.bindings = [];
                        for (let j = 0; j < message.bindings.length; ++j)
                            object.bindings[j] = $root.baml_bridge.cffi.v1.BamlTyAssociatedBinding.toObject(message.bindings[j], options, q + 1);
                    }
                    if (message.live != null && message.hasOwnProperty("live")) {
                        if (typeof BigInt !== "undefined" && options.longs === BigInt)
                            object.live = typeof message.live === "number" ? BigInt(message.live) : $util.Long.fromBits(message.live.low >>> 0, message.live.high >>> 0, true).toBigInt();
                        else if (typeof message.live === "number")
                            object.live = options.longs === String ? String(message.live) : message.live;
                        else
                            object.live = options.longs === String ? $util.Long.prototype.toString.call(message.live) : options.longs === Number ? new $util.LongBits(message.live.low >>> 0, message.live.high >>> 0).toNumber(true) : message.live;
                        if (options.oneofs)
                            object.head = "live";
                    }
                    if (message.anonymousLabel != null && message.hasOwnProperty("anonymousLabel")) {
                        object.anonymousLabel = message.anonymousLabel;
                        if (options.oneofs)
                            object.head = "anonymousLabel";
                    }
                    return object;
                };

                BamlTyInterface.prototype.toJSON = function toJSON() {
                    return this.constructor.toObject(this, $protobuf.util.toJSONOptions);
                };

                BamlTyInterface.getTypeUrl = function getTypeUrl(typeUrlPrefix) {
                    if (typeUrlPrefix === undefined) {
                        typeUrlPrefix = "type.googleapis.com";
                    }
                    return typeUrlPrefix + "/baml_bridge.cffi.v1.BamlTyInterface";
                };

                return BamlTyInterface;
            })();

            v1.BamlTyAssociatedBinding = (function() {

                function BamlTyAssociatedBinding(properties) {
                    if (properties)
                        for (let keys = Object.keys(properties), i = 0; i < keys.length; ++i)
                            if (properties[keys[i]] != null && keys[i] !== "__proto__")
                                this[keys[i]] = properties[keys[i]];
                }

                BamlTyAssociatedBinding.prototype.name = "";

                BamlTyAssociatedBinding.prototype.ty = null;

                BamlTyAssociatedBinding.create = function create(properties) {
                    return new BamlTyAssociatedBinding(properties);
                };

                BamlTyAssociatedBinding.encode = function encode(message, writer, q) {
                    if (!writer)
                        writer = $Writer.create();
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    if (message.name != null && Object.hasOwnProperty.call(message, "name"))
                        writer.uint32(10).string(message.name);
                    if (message.ty != null && Object.hasOwnProperty.call(message, "ty"))
                        $root.baml_bridge.cffi.v1.BamlTy.encode(message.ty, writer.uint32(18).fork(), q + 1).ldelim();
                    return writer;
                };

                BamlTyAssociatedBinding.encodeDelimited = function encodeDelimited(message, writer) {
                    return this.encode(message, writer && writer.len ? writer.fork() : writer).ldelim();
                };

                BamlTyAssociatedBinding.decode = function decode(reader, length, error, long) {
                    if (!(reader instanceof $Reader))
                        reader = $Reader.create(reader);
                    if (long === undefined)
                        long = 0;
                    if (long > $Reader.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let end = length === undefined ? reader.len : reader.pos + length, message = new $root.baml_bridge.cffi.v1.BamlTyAssociatedBinding();
                    while (reader.pos < end) {
                        let tag = reader.uint32();
                        if (tag === error)
                            break;
                        switch (tag >>> 3) {
                        case 1: {
                                message.name = reader.string();
                                break;
                            }
                        case 2: {
                                message.ty = $root.baml_bridge.cffi.v1.BamlTy.decode(reader, reader.uint32(), undefined, long + 1);
                                break;
                            }
                        default:
                            reader.skipType(tag & 7, long);
                            break;
                        }
                    }
                    return message;
                };

                BamlTyAssociatedBinding.decodeDelimited = function decodeDelimited(reader) {
                    if (!(reader instanceof $Reader))
                        reader = new $Reader(reader);
                    return this.decode(reader, reader.uint32());
                };

                BamlTyAssociatedBinding.verify = function verify(message, long) {
                    if (typeof message !== "object" || message === null)
                        return "object expected";
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        return "maximum nesting depth exceeded";
                    if (message.name != null && message.hasOwnProperty("name"))
                        if (!$util.isString(message.name))
                            return "name: string expected";
                    if (message.ty != null && message.hasOwnProperty("ty")) {
                        let error = $root.baml_bridge.cffi.v1.BamlTy.verify(message.ty, long + 1);
                        if (error)
                            return "ty." + error;
                    }
                    return null;
                };

                BamlTyAssociatedBinding.fromObject = function fromObject(object, long) {
                    if (object instanceof $root.baml_bridge.cffi.v1.BamlTyAssociatedBinding)
                        return object;
                    if (!$util.isObject(object))
                        throw TypeError(".baml_bridge.cffi.v1.BamlTyAssociatedBinding: object expected");
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let message = new $root.baml_bridge.cffi.v1.BamlTyAssociatedBinding();
                    if (object.name != null)
                        message.name = String(object.name);
                    if (object.ty != null) {
                        if (!$util.isObject(object.ty))
                            throw TypeError(".baml_bridge.cffi.v1.BamlTyAssociatedBinding.ty: object expected");
                        message.ty = $root.baml_bridge.cffi.v1.BamlTy.fromObject(object.ty, long + 1);
                    }
                    return message;
                };

                BamlTyAssociatedBinding.toObject = function toObject(message, options, q) {
                    if (!options)
                        options = {};
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    let object = {};
                    if (options.defaults) {
                        object.name = "";
                        object.ty = null;
                    }
                    if (message.name != null && message.hasOwnProperty("name"))
                        object.name = message.name;
                    if (message.ty != null && message.hasOwnProperty("ty"))
                        object.ty = $root.baml_bridge.cffi.v1.BamlTy.toObject(message.ty, options, q + 1);
                    return object;
                };

                BamlTyAssociatedBinding.prototype.toJSON = function toJSON() {
                    return this.constructor.toObject(this, $protobuf.util.toJSONOptions);
                };

                BamlTyAssociatedBinding.getTypeUrl = function getTypeUrl(typeUrlPrefix) {
                    if (typeUrlPrefix === undefined) {
                        typeUrlPrefix = "type.googleapis.com";
                    }
                    return typeUrlPrefix + "/baml_bridge.cffi.v1.BamlTyAssociatedBinding";
                };

                return BamlTyAssociatedBinding;
            })();

            v1.BamlTyEnumVariant = (function() {

                function BamlTyEnumVariant(properties) {
                    if (properties)
                        for (let keys = Object.keys(properties), i = 0; i < keys.length; ++i)
                            if (properties[keys[i]] != null && keys[i] !== "__proto__")
                                this[keys[i]] = properties[keys[i]];
                }

                BamlTyEnumVariant.prototype.name = null;

                BamlTyEnumVariant.prototype.live = null;

                BamlTyEnumVariant.prototype.anonymousLabel = null;

                BamlTyEnumVariant.prototype.variant = "";

                let $oneOfFields;

                Object.defineProperty(BamlTyEnumVariant.prototype, "head", {
                    get: $util.oneOfGetter($oneOfFields = ["name", "live", "anonymousLabel"]),
                    set: $util.oneOfSetter($oneOfFields)
                });

                BamlTyEnumVariant.create = function create(properties) {
                    return new BamlTyEnumVariant(properties);
                };

                BamlTyEnumVariant.encode = function encode(message, writer, q) {
                    if (!writer)
                        writer = $Writer.create();
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    if (message.name != null && Object.hasOwnProperty.call(message, "name"))
                        writer.uint32(10).string(message.name);
                    if (message.variant != null && Object.hasOwnProperty.call(message, "variant"))
                        writer.uint32(18).string(message.variant);
                    if (message.live != null && Object.hasOwnProperty.call(message, "live"))
                        writer.uint32(24).uint64(message.live);
                    if (message.anonymousLabel != null && Object.hasOwnProperty.call(message, "anonymousLabel"))
                        writer.uint32(34).string(message.anonymousLabel);
                    return writer;
                };

                BamlTyEnumVariant.encodeDelimited = function encodeDelimited(message, writer) {
                    return this.encode(message, writer && writer.len ? writer.fork() : writer).ldelim();
                };

                BamlTyEnumVariant.decode = function decode(reader, length, error, long) {
                    if (!(reader instanceof $Reader))
                        reader = $Reader.create(reader);
                    if (long === undefined)
                        long = 0;
                    if (long > $Reader.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let end = length === undefined ? reader.len : reader.pos + length, message = new $root.baml_bridge.cffi.v1.BamlTyEnumVariant();
                    while (reader.pos < end) {
                        let tag = reader.uint32();
                        if (tag === error)
                            break;
                        switch (tag >>> 3) {
                        case 1: {
                                message.name = reader.string();
                                break;
                            }
                        case 3: {
                                message.live = reader.uint64();
                                break;
                            }
                        case 4: {
                                message.anonymousLabel = reader.string();
                                break;
                            }
                        case 2: {
                                message.variant = reader.string();
                                break;
                            }
                        default:
                            reader.skipType(tag & 7, long);
                            break;
                        }
                    }
                    return message;
                };

                BamlTyEnumVariant.decodeDelimited = function decodeDelimited(reader) {
                    if (!(reader instanceof $Reader))
                        reader = new $Reader(reader);
                    return this.decode(reader, reader.uint32());
                };

                BamlTyEnumVariant.verify = function verify(message, long) {
                    if (typeof message !== "object" || message === null)
                        return "object expected";
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        return "maximum nesting depth exceeded";
                    let properties = {};
                    if (message.name != null && message.hasOwnProperty("name")) {
                        properties.head = 1;
                        if (!$util.isString(message.name))
                            return "name: string expected";
                    }
                    if (message.live != null && message.hasOwnProperty("live")) {
                        if (properties.head === 1)
                            return "head: multiple values";
                        properties.head = 1;
                        if (!$util.isInteger(message.live) && !(message.live && $util.isInteger(message.live.low) && $util.isInteger(message.live.high)))
                            return "live: integer|Long expected";
                    }
                    if (message.anonymousLabel != null && message.hasOwnProperty("anonymousLabel")) {
                        if (properties.head === 1)
                            return "head: multiple values";
                        properties.head = 1;
                        if (!$util.isString(message.anonymousLabel))
                            return "anonymousLabel: string expected";
                    }
                    if (message.variant != null && message.hasOwnProperty("variant"))
                        if (!$util.isString(message.variant))
                            return "variant: string expected";
                    return null;
                };

                BamlTyEnumVariant.fromObject = function fromObject(object, long) {
                    if (object instanceof $root.baml_bridge.cffi.v1.BamlTyEnumVariant)
                        return object;
                    if (!$util.isObject(object))
                        throw TypeError(".baml_bridge.cffi.v1.BamlTyEnumVariant: object expected");
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let message = new $root.baml_bridge.cffi.v1.BamlTyEnumVariant();
                    if (object.name != null)
                        message.name = String(object.name);
                    if (object.live != null)
                        if ($util.Long)
                            message.live = $util.Long.fromValue(object.live, true);
                        else if (typeof object.live === "string")
                            message.live = parseInt(object.live, 10);
                        else if (typeof object.live === "number")
                            message.live = object.live;
                        else if (typeof object.live === "object")
                            message.live = new $util.LongBits(object.live.low >>> 0, object.live.high >>> 0).toNumber(true);
                    if (object.anonymousLabel != null)
                        message.anonymousLabel = String(object.anonymousLabel);
                    if (object.variant != null)
                        message.variant = String(object.variant);
                    return message;
                };

                BamlTyEnumVariant.toObject = function toObject(message, options, q) {
                    if (!options)
                        options = {};
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    let object = {};
                    if (options.defaults)
                        object.variant = "";
                    if (message.name != null && message.hasOwnProperty("name")) {
                        object.name = message.name;
                        if (options.oneofs)
                            object.head = "name";
                    }
                    if (message.variant != null && message.hasOwnProperty("variant"))
                        object.variant = message.variant;
                    if (message.live != null && message.hasOwnProperty("live")) {
                        if (typeof BigInt !== "undefined" && options.longs === BigInt)
                            object.live = typeof message.live === "number" ? BigInt(message.live) : $util.Long.fromBits(message.live.low >>> 0, message.live.high >>> 0, true).toBigInt();
                        else if (typeof message.live === "number")
                            object.live = options.longs === String ? String(message.live) : message.live;
                        else
                            object.live = options.longs === String ? $util.Long.prototype.toString.call(message.live) : options.longs === Number ? new $util.LongBits(message.live.low >>> 0, message.live.high >>> 0).toNumber(true) : message.live;
                        if (options.oneofs)
                            object.head = "live";
                    }
                    if (message.anonymousLabel != null && message.hasOwnProperty("anonymousLabel")) {
                        object.anonymousLabel = message.anonymousLabel;
                        if (options.oneofs)
                            object.head = "anonymousLabel";
                    }
                    return object;
                };

                BamlTyEnumVariant.prototype.toJSON = function toJSON() {
                    return this.constructor.toObject(this, $protobuf.util.toJSONOptions);
                };

                BamlTyEnumVariant.getTypeUrl = function getTypeUrl(typeUrlPrefix) {
                    if (typeUrlPrefix === undefined) {
                        typeUrlPrefix = "type.googleapis.com";
                    }
                    return typeUrlPrefix + "/baml_bridge.cffi.v1.BamlTyEnumVariant";
                };

                return BamlTyEnumVariant;
            })();

            v1.BamlTyFunctionParamMode = (function() {
                const valuesById = {}, values = Object.create(valuesById);
                values[valuesById[0] = "BAML_TY_FUNCTION_PARAM_MODE_UNSPECIFIED"] = 0;
                values[valuesById[1] = "BAML_TY_FUNCTION_PARAM_MODE_REQUIRED"] = 1;
                values[valuesById[2] = "BAML_TY_FUNCTION_PARAM_MODE_OPTIONAL"] = 2;
                return values;
            })();

            v1.BamlTyFunctionParam = (function() {

                function BamlTyFunctionParam(properties) {
                    if (properties)
                        for (let keys = Object.keys(properties), i = 0; i < keys.length; ++i)
                            if (properties[keys[i]] != null && keys[i] !== "__proto__")
                                this[keys[i]] = properties[keys[i]];
                }

                BamlTyFunctionParam.prototype.name = null;

                BamlTyFunctionParam.prototype.ty = null;

                BamlTyFunctionParam.prototype.mode = 0;

                let $oneOfFields;

                Object.defineProperty(BamlTyFunctionParam.prototype, "_name", {
                    get: $util.oneOfGetter($oneOfFields = ["name"]),
                    set: $util.oneOfSetter($oneOfFields)
                });

                BamlTyFunctionParam.create = function create(properties) {
                    return new BamlTyFunctionParam(properties);
                };

                BamlTyFunctionParam.encode = function encode(message, writer, q) {
                    if (!writer)
                        writer = $Writer.create();
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    if (message.name != null && Object.hasOwnProperty.call(message, "name"))
                        writer.uint32(10).string(message.name);
                    if (message.ty != null && Object.hasOwnProperty.call(message, "ty"))
                        $root.baml_bridge.cffi.v1.BamlTy.encode(message.ty, writer.uint32(18).fork(), q + 1).ldelim();
                    if (message.mode != null && Object.hasOwnProperty.call(message, "mode"))
                        writer.uint32(24).int32(message.mode);
                    return writer;
                };

                BamlTyFunctionParam.encodeDelimited = function encodeDelimited(message, writer) {
                    return this.encode(message, writer && writer.len ? writer.fork() : writer).ldelim();
                };

                BamlTyFunctionParam.decode = function decode(reader, length, error, long) {
                    if (!(reader instanceof $Reader))
                        reader = $Reader.create(reader);
                    if (long === undefined)
                        long = 0;
                    if (long > $Reader.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let end = length === undefined ? reader.len : reader.pos + length, message = new $root.baml_bridge.cffi.v1.BamlTyFunctionParam();
                    while (reader.pos < end) {
                        let tag = reader.uint32();
                        if (tag === error)
                            break;
                        switch (tag >>> 3) {
                        case 1: {
                                message.name = reader.string();
                                break;
                            }
                        case 2: {
                                message.ty = $root.baml_bridge.cffi.v1.BamlTy.decode(reader, reader.uint32(), undefined, long + 1);
                                break;
                            }
                        case 3: {
                                message.mode = reader.int32();
                                break;
                            }
                        default:
                            reader.skipType(tag & 7, long);
                            break;
                        }
                    }
                    return message;
                };

                BamlTyFunctionParam.decodeDelimited = function decodeDelimited(reader) {
                    if (!(reader instanceof $Reader))
                        reader = new $Reader(reader);
                    return this.decode(reader, reader.uint32());
                };

                BamlTyFunctionParam.verify = function verify(message, long) {
                    if (typeof message !== "object" || message === null)
                        return "object expected";
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        return "maximum nesting depth exceeded";
                    let properties = {};
                    if (message.name != null && message.hasOwnProperty("name")) {
                        properties._name = 1;
                        if (!$util.isString(message.name))
                            return "name: string expected";
                    }
                    if (message.ty != null && message.hasOwnProperty("ty")) {
                        let error = $root.baml_bridge.cffi.v1.BamlTy.verify(message.ty, long + 1);
                        if (error)
                            return "ty." + error;
                    }
                    if (message.mode != null && message.hasOwnProperty("mode"))
                        switch (message.mode) {
                        default:
                            return "mode: enum value expected";
                        case 0:
                        case 1:
                        case 2:
                            break;
                        }
                    return null;
                };

                BamlTyFunctionParam.fromObject = function fromObject(object, long) {
                    if (object instanceof $root.baml_bridge.cffi.v1.BamlTyFunctionParam)
                        return object;
                    if (!$util.isObject(object))
                        throw TypeError(".baml_bridge.cffi.v1.BamlTyFunctionParam: object expected");
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let message = new $root.baml_bridge.cffi.v1.BamlTyFunctionParam();
                    if (object.name != null)
                        message.name = String(object.name);
                    if (object.ty != null) {
                        if (!$util.isObject(object.ty))
                            throw TypeError(".baml_bridge.cffi.v1.BamlTyFunctionParam.ty: object expected");
                        message.ty = $root.baml_bridge.cffi.v1.BamlTy.fromObject(object.ty, long + 1);
                    }
                    switch (object.mode) {
                    default:
                        if (typeof object.mode === "number") {
                            message.mode = object.mode;
                            break;
                        }
                        break;
                    case "BAML_TY_FUNCTION_PARAM_MODE_UNSPECIFIED":
                    case 0:
                        message.mode = 0;
                        break;
                    case "BAML_TY_FUNCTION_PARAM_MODE_REQUIRED":
                    case 1:
                        message.mode = 1;
                        break;
                    case "BAML_TY_FUNCTION_PARAM_MODE_OPTIONAL":
                    case 2:
                        message.mode = 2;
                        break;
                    }
                    return message;
                };

                BamlTyFunctionParam.toObject = function toObject(message, options, q) {
                    if (!options)
                        options = {};
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    let object = {};
                    if (options.defaults) {
                        object.ty = null;
                        object.mode = options.enums === String ? "BAML_TY_FUNCTION_PARAM_MODE_UNSPECIFIED" : 0;
                    }
                    if (message.name != null && message.hasOwnProperty("name")) {
                        object.name = message.name;
                        if (options.oneofs)
                            object._name = "name";
                    }
                    if (message.ty != null && message.hasOwnProperty("ty"))
                        object.ty = $root.baml_bridge.cffi.v1.BamlTy.toObject(message.ty, options, q + 1);
                    if (message.mode != null && message.hasOwnProperty("mode"))
                        object.mode = options.enums === String ? $root.baml_bridge.cffi.v1.BamlTyFunctionParamMode[message.mode] === undefined ? message.mode : $root.baml_bridge.cffi.v1.BamlTyFunctionParamMode[message.mode] : message.mode;
                    return object;
                };

                BamlTyFunctionParam.prototype.toJSON = function toJSON() {
                    return this.constructor.toObject(this, $protobuf.util.toJSONOptions);
                };

                BamlTyFunctionParam.getTypeUrl = function getTypeUrl(typeUrlPrefix) {
                    if (typeUrlPrefix === undefined) {
                        typeUrlPrefix = "type.googleapis.com";
                    }
                    return typeUrlPrefix + "/baml_bridge.cffi.v1.BamlTyFunctionParam";
                };

                return BamlTyFunctionParam;
            })();

            v1.BamlTyFunction = (function() {

                function BamlTyFunction(properties) {
                    this.genericParams = [];
                    this.params = [];
                    if (properties)
                        for (let keys = Object.keys(properties), i = 0; i < keys.length; ++i)
                            if (properties[keys[i]] != null && keys[i] !== "__proto__")
                                this[keys[i]] = properties[keys[i]];
                }

                BamlTyFunction.prototype.genericParams = $util.emptyArray;

                BamlTyFunction.prototype.params = $util.emptyArray;

                BamlTyFunction.prototype.ret = null;

                BamlTyFunction.prototype.throws = null;

                BamlTyFunction.create = function create(properties) {
                    return new BamlTyFunction(properties);
                };

                BamlTyFunction.encode = function encode(message, writer, q) {
                    if (!writer)
                        writer = $Writer.create();
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    if (message.genericParams != null && message.genericParams.length)
                        for (let i = 0; i < message.genericParams.length; ++i)
                            writer.uint32(10).string(message.genericParams[i]);
                    if (message.params != null && message.params.length)
                        for (let i = 0; i < message.params.length; ++i)
                            $root.baml_bridge.cffi.v1.BamlTyFunctionParam.encode(message.params[i], writer.uint32(26).fork(), q + 1).ldelim();
                    if (message.ret != null && Object.hasOwnProperty.call(message, "ret"))
                        $root.baml_bridge.cffi.v1.BamlTy.encode(message.ret, writer.uint32(34).fork(), q + 1).ldelim();
                    if (message.throws != null && Object.hasOwnProperty.call(message, "throws"))
                        $root.baml_bridge.cffi.v1.BamlTy.encode(message.throws, writer.uint32(42).fork(), q + 1).ldelim();
                    return writer;
                };

                BamlTyFunction.encodeDelimited = function encodeDelimited(message, writer) {
                    return this.encode(message, writer && writer.len ? writer.fork() : writer).ldelim();
                };

                BamlTyFunction.decode = function decode(reader, length, error, long) {
                    if (!(reader instanceof $Reader))
                        reader = $Reader.create(reader);
                    if (long === undefined)
                        long = 0;
                    if (long > $Reader.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let end = length === undefined ? reader.len : reader.pos + length, message = new $root.baml_bridge.cffi.v1.BamlTyFunction();
                    while (reader.pos < end) {
                        let tag = reader.uint32();
                        if (tag === error)
                            break;
                        switch (tag >>> 3) {
                        case 1: {
                                if (!(message.genericParams && message.genericParams.length))
                                    message.genericParams = [];
                                message.genericParams.push(reader.string());
                                break;
                            }
                        case 3: {
                                if (!(message.params && message.params.length))
                                    message.params = [];
                                message.params.push($root.baml_bridge.cffi.v1.BamlTyFunctionParam.decode(reader, reader.uint32(), undefined, long + 1));
                                break;
                            }
                        case 4: {
                                message.ret = $root.baml_bridge.cffi.v1.BamlTy.decode(reader, reader.uint32(), undefined, long + 1);
                                break;
                            }
                        case 5: {
                                message.throws = $root.baml_bridge.cffi.v1.BamlTy.decode(reader, reader.uint32(), undefined, long + 1);
                                break;
                            }
                        default:
                            reader.skipType(tag & 7, long);
                            break;
                        }
                    }
                    return message;
                };

                BamlTyFunction.decodeDelimited = function decodeDelimited(reader) {
                    if (!(reader instanceof $Reader))
                        reader = new $Reader(reader);
                    return this.decode(reader, reader.uint32());
                };

                BamlTyFunction.verify = function verify(message, long) {
                    if (typeof message !== "object" || message === null)
                        return "object expected";
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        return "maximum nesting depth exceeded";
                    if (message.genericParams != null && message.hasOwnProperty("genericParams")) {
                        if (!Array.isArray(message.genericParams))
                            return "genericParams: array expected";
                        for (let i = 0; i < message.genericParams.length; ++i)
                            if (!$util.isString(message.genericParams[i]))
                                return "genericParams: string[] expected";
                    }
                    if (message.params != null && message.hasOwnProperty("params")) {
                        if (!Array.isArray(message.params))
                            return "params: array expected";
                        for (let i = 0; i < message.params.length; ++i) {
                            let error = $root.baml_bridge.cffi.v1.BamlTyFunctionParam.verify(message.params[i], long + 1);
                            if (error)
                                return "params." + error;
                        }
                    }
                    if (message.ret != null && message.hasOwnProperty("ret")) {
                        let error = $root.baml_bridge.cffi.v1.BamlTy.verify(message.ret, long + 1);
                        if (error)
                            return "ret." + error;
                    }
                    if (message.throws != null && message.hasOwnProperty("throws")) {
                        let error = $root.baml_bridge.cffi.v1.BamlTy.verify(message.throws, long + 1);
                        if (error)
                            return "throws." + error;
                    }
                    return null;
                };

                BamlTyFunction.fromObject = function fromObject(object, long) {
                    if (object instanceof $root.baml_bridge.cffi.v1.BamlTyFunction)
                        return object;
                    if (!$util.isObject(object))
                        throw TypeError(".baml_bridge.cffi.v1.BamlTyFunction: object expected");
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let message = new $root.baml_bridge.cffi.v1.BamlTyFunction();
                    if (object.genericParams) {
                        if (!Array.isArray(object.genericParams))
                            throw TypeError(".baml_bridge.cffi.v1.BamlTyFunction.genericParams: array expected");
                        message.genericParams = [];
                        for (let i = 0; i < object.genericParams.length; ++i)
                            message.genericParams[i] = String(object.genericParams[i]);
                    }
                    if (object.params) {
                        if (!Array.isArray(object.params))
                            throw TypeError(".baml_bridge.cffi.v1.BamlTyFunction.params: array expected");
                        message.params = [];
                        for (let i = 0; i < object.params.length; ++i) {
                            if (!$util.isObject(object.params[i]))
                                throw TypeError(".baml_bridge.cffi.v1.BamlTyFunction.params: object expected");
                            message.params[i] = $root.baml_bridge.cffi.v1.BamlTyFunctionParam.fromObject(object.params[i], long + 1);
                        }
                    }
                    if (object.ret != null) {
                        if (!$util.isObject(object.ret))
                            throw TypeError(".baml_bridge.cffi.v1.BamlTyFunction.ret: object expected");
                        message.ret = $root.baml_bridge.cffi.v1.BamlTy.fromObject(object.ret, long + 1);
                    }
                    if (object.throws != null) {
                        if (!$util.isObject(object.throws))
                            throw TypeError(".baml_bridge.cffi.v1.BamlTyFunction.throws: object expected");
                        message.throws = $root.baml_bridge.cffi.v1.BamlTy.fromObject(object.throws, long + 1);
                    }
                    return message;
                };

                BamlTyFunction.toObject = function toObject(message, options, q) {
                    if (!options)
                        options = {};
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    let object = {};
                    if (options.arrays || options.defaults) {
                        object.genericParams = [];
                        object.params = [];
                    }
                    if (options.defaults) {
                        object.ret = null;
                        object.throws = null;
                    }
                    if (message.genericParams && message.genericParams.length) {
                        object.genericParams = [];
                        for (let j = 0; j < message.genericParams.length; ++j)
                            object.genericParams[j] = message.genericParams[j];
                    }
                    if (message.params && message.params.length) {
                        object.params = [];
                        for (let j = 0; j < message.params.length; ++j)
                            object.params[j] = $root.baml_bridge.cffi.v1.BamlTyFunctionParam.toObject(message.params[j], options, q + 1);
                    }
                    if (message.ret != null && message.hasOwnProperty("ret"))
                        object.ret = $root.baml_bridge.cffi.v1.BamlTy.toObject(message.ret, options, q + 1);
                    if (message.throws != null && message.hasOwnProperty("throws"))
                        object.throws = $root.baml_bridge.cffi.v1.BamlTy.toObject(message.throws, options, q + 1);
                    return object;
                };

                BamlTyFunction.prototype.toJSON = function toJSON() {
                    return this.constructor.toObject(this, $protobuf.util.toJSONOptions);
                };

                BamlTyFunction.getTypeUrl = function getTypeUrl(typeUrlPrefix) {
                    if (typeUrlPrefix === undefined) {
                        typeUrlPrefix = "type.googleapis.com";
                    }
                    return typeUrlPrefix + "/baml_bridge.cffi.v1.BamlTyFunction";
                };

                return BamlTyFunction;
            })();

            v1.BamlTyFuture = (function() {

                function BamlTyFuture(properties) {
                    if (properties)
                        for (let keys = Object.keys(properties), i = 0; i < keys.length; ++i)
                            if (properties[keys[i]] != null && keys[i] !== "__proto__")
                                this[keys[i]] = properties[keys[i]];
                }

                BamlTyFuture.prototype.value = null;

                BamlTyFuture.prototype.error = null;

                BamlTyFuture.create = function create(properties) {
                    return new BamlTyFuture(properties);
                };

                BamlTyFuture.encode = function encode(message, writer, q) {
                    if (!writer)
                        writer = $Writer.create();
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    if (message.value != null && Object.hasOwnProperty.call(message, "value"))
                        $root.baml_bridge.cffi.v1.BamlTy.encode(message.value, writer.uint32(10).fork(), q + 1).ldelim();
                    if (message.error != null && Object.hasOwnProperty.call(message, "error"))
                        $root.baml_bridge.cffi.v1.BamlTy.encode(message.error, writer.uint32(18).fork(), q + 1).ldelim();
                    return writer;
                };

                BamlTyFuture.encodeDelimited = function encodeDelimited(message, writer) {
                    return this.encode(message, writer && writer.len ? writer.fork() : writer).ldelim();
                };

                BamlTyFuture.decode = function decode(reader, length, error, long) {
                    if (!(reader instanceof $Reader))
                        reader = $Reader.create(reader);
                    if (long === undefined)
                        long = 0;
                    if (long > $Reader.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let end = length === undefined ? reader.len : reader.pos + length, message = new $root.baml_bridge.cffi.v1.BamlTyFuture();
                    while (reader.pos < end) {
                        let tag = reader.uint32();
                        if (tag === error)
                            break;
                        switch (tag >>> 3) {
                        case 1: {
                                message.value = $root.baml_bridge.cffi.v1.BamlTy.decode(reader, reader.uint32(), undefined, long + 1);
                                break;
                            }
                        case 2: {
                                message.error = $root.baml_bridge.cffi.v1.BamlTy.decode(reader, reader.uint32(), undefined, long + 1);
                                break;
                            }
                        default:
                            reader.skipType(tag & 7, long);
                            break;
                        }
                    }
                    return message;
                };

                BamlTyFuture.decodeDelimited = function decodeDelimited(reader) {
                    if (!(reader instanceof $Reader))
                        reader = new $Reader(reader);
                    return this.decode(reader, reader.uint32());
                };

                BamlTyFuture.verify = function verify(message, long) {
                    if (typeof message !== "object" || message === null)
                        return "object expected";
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        return "maximum nesting depth exceeded";
                    if (message.value != null && message.hasOwnProperty("value")) {
                        let error = $root.baml_bridge.cffi.v1.BamlTy.verify(message.value, long + 1);
                        if (error)
                            return "value." + error;
                    }
                    if (message.error != null && message.hasOwnProperty("error")) {
                        let error = $root.baml_bridge.cffi.v1.BamlTy.verify(message.error, long + 1);
                        if (error)
                            return "error." + error;
                    }
                    return null;
                };

                BamlTyFuture.fromObject = function fromObject(object, long) {
                    if (object instanceof $root.baml_bridge.cffi.v1.BamlTyFuture)
                        return object;
                    if (!$util.isObject(object))
                        throw TypeError(".baml_bridge.cffi.v1.BamlTyFuture: object expected");
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let message = new $root.baml_bridge.cffi.v1.BamlTyFuture();
                    if (object.value != null) {
                        if (!$util.isObject(object.value))
                            throw TypeError(".baml_bridge.cffi.v1.BamlTyFuture.value: object expected");
                        message.value = $root.baml_bridge.cffi.v1.BamlTy.fromObject(object.value, long + 1);
                    }
                    if (object.error != null) {
                        if (!$util.isObject(object.error))
                            throw TypeError(".baml_bridge.cffi.v1.BamlTyFuture.error: object expected");
                        message.error = $root.baml_bridge.cffi.v1.BamlTy.fromObject(object.error, long + 1);
                    }
                    return message;
                };

                BamlTyFuture.toObject = function toObject(message, options, q) {
                    if (!options)
                        options = {};
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    let object = {};
                    if (options.defaults) {
                        object.value = null;
                        object.error = null;
                    }
                    if (message.value != null && message.hasOwnProperty("value"))
                        object.value = $root.baml_bridge.cffi.v1.BamlTy.toObject(message.value, options, q + 1);
                    if (message.error != null && message.hasOwnProperty("error"))
                        object.error = $root.baml_bridge.cffi.v1.BamlTy.toObject(message.error, options, q + 1);
                    return object;
                };

                BamlTyFuture.prototype.toJSON = function toJSON() {
                    return this.constructor.toObject(this, $protobuf.util.toJSONOptions);
                };

                BamlTyFuture.getTypeUrl = function getTypeUrl(typeUrlPrefix) {
                    if (typeUrlPrefix === undefined) {
                        typeUrlPrefix = "type.googleapis.com";
                    }
                    return typeUrlPrefix + "/baml_bridge.cffi.v1.BamlTyFuture";
                };

                return BamlTyFuture;
            })();

            v1.BamlTyMetaType = (function() {

                function BamlTyMetaType(properties) {
                    if (properties)
                        for (let keys = Object.keys(properties), i = 0; i < keys.length; ++i)
                            if (properties[keys[i]] != null && keys[i] !== "__proto__")
                                this[keys[i]] = properties[keys[i]];
                }

                BamlTyMetaType.create = function create(properties) {
                    return new BamlTyMetaType(properties);
                };

                BamlTyMetaType.encode = function encode(message, writer, q) {
                    if (!writer)
                        writer = $Writer.create();
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    return writer;
                };

                BamlTyMetaType.encodeDelimited = function encodeDelimited(message, writer) {
                    return this.encode(message, writer && writer.len ? writer.fork() : writer).ldelim();
                };

                BamlTyMetaType.decode = function decode(reader, length, error, long) {
                    if (!(reader instanceof $Reader))
                        reader = $Reader.create(reader);
                    if (long === undefined)
                        long = 0;
                    if (long > $Reader.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let end = length === undefined ? reader.len : reader.pos + length, message = new $root.baml_bridge.cffi.v1.BamlTyMetaType();
                    while (reader.pos < end) {
                        let tag = reader.uint32();
                        if (tag === error)
                            break;
                        switch (tag >>> 3) {
                        default:
                            reader.skipType(tag & 7, long);
                            break;
                        }
                    }
                    return message;
                };

                BamlTyMetaType.decodeDelimited = function decodeDelimited(reader) {
                    if (!(reader instanceof $Reader))
                        reader = new $Reader(reader);
                    return this.decode(reader, reader.uint32());
                };

                BamlTyMetaType.verify = function verify(message, long) {
                    if (typeof message !== "object" || message === null)
                        return "object expected";
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        return "maximum nesting depth exceeded";
                    return null;
                };

                BamlTyMetaType.fromObject = function fromObject(object, long) {
                    if (object instanceof $root.baml_bridge.cffi.v1.BamlTyMetaType)
                        return object;
                    if (!$util.isObject(object))
                        throw TypeError(".baml_bridge.cffi.v1.BamlTyMetaType: object expected");
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    return new $root.baml_bridge.cffi.v1.BamlTyMetaType();
                };

                BamlTyMetaType.toObject = function toObject() {
                    return {};
                };

                BamlTyMetaType.prototype.toJSON = function toJSON() {
                    return this.constructor.toObject(this, $protobuf.util.toJSONOptions);
                };

                BamlTyMetaType.getTypeUrl = function getTypeUrl(typeUrlPrefix) {
                    if (typeUrlPrefix === undefined) {
                        typeUrlPrefix = "type.googleapis.com";
                    }
                    return typeUrlPrefix + "/baml_bridge.cffi.v1.BamlTyMetaType";
                };

                return BamlTyMetaType;
            })();

            v1.BamlTyResource = (function() {

                function BamlTyResource(properties) {
                    if (properties)
                        for (let keys = Object.keys(properties), i = 0; i < keys.length; ++i)
                            if (properties[keys[i]] != null && keys[i] !== "__proto__")
                                this[keys[i]] = properties[keys[i]];
                }

                BamlTyResource.create = function create(properties) {
                    return new BamlTyResource(properties);
                };

                BamlTyResource.encode = function encode(message, writer, q) {
                    if (!writer)
                        writer = $Writer.create();
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    return writer;
                };

                BamlTyResource.encodeDelimited = function encodeDelimited(message, writer) {
                    return this.encode(message, writer && writer.len ? writer.fork() : writer).ldelim();
                };

                BamlTyResource.decode = function decode(reader, length, error, long) {
                    if (!(reader instanceof $Reader))
                        reader = $Reader.create(reader);
                    if (long === undefined)
                        long = 0;
                    if (long > $Reader.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let end = length === undefined ? reader.len : reader.pos + length, message = new $root.baml_bridge.cffi.v1.BamlTyResource();
                    while (reader.pos < end) {
                        let tag = reader.uint32();
                        if (tag === error)
                            break;
                        switch (tag >>> 3) {
                        default:
                            reader.skipType(tag & 7, long);
                            break;
                        }
                    }
                    return message;
                };

                BamlTyResource.decodeDelimited = function decodeDelimited(reader) {
                    if (!(reader instanceof $Reader))
                        reader = new $Reader(reader);
                    return this.decode(reader, reader.uint32());
                };

                BamlTyResource.verify = function verify(message, long) {
                    if (typeof message !== "object" || message === null)
                        return "object expected";
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        return "maximum nesting depth exceeded";
                    return null;
                };

                BamlTyResource.fromObject = function fromObject(object, long) {
                    if (object instanceof $root.baml_bridge.cffi.v1.BamlTyResource)
                        return object;
                    if (!$util.isObject(object))
                        throw TypeError(".baml_bridge.cffi.v1.BamlTyResource: object expected");
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    return new $root.baml_bridge.cffi.v1.BamlTyResource();
                };

                BamlTyResource.toObject = function toObject() {
                    return {};
                };

                BamlTyResource.prototype.toJSON = function toJSON() {
                    return this.constructor.toObject(this, $protobuf.util.toJSONOptions);
                };

                BamlTyResource.getTypeUrl = function getTypeUrl(typeUrlPrefix) {
                    if (typeUrlPrefix === undefined) {
                        typeUrlPrefix = "type.googleapis.com";
                    }
                    return typeUrlPrefix + "/baml_bridge.cffi.v1.BamlTyResource";
                };

                return BamlTyResource;
            })();

            v1.BamlTyPromptAst = (function() {

                function BamlTyPromptAst(properties) {
                    if (properties)
                        for (let keys = Object.keys(properties), i = 0; i < keys.length; ++i)
                            if (properties[keys[i]] != null && keys[i] !== "__proto__")
                                this[keys[i]] = properties[keys[i]];
                }

                BamlTyPromptAst.create = function create(properties) {
                    return new BamlTyPromptAst(properties);
                };

                BamlTyPromptAst.encode = function encode(message, writer, q) {
                    if (!writer)
                        writer = $Writer.create();
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    return writer;
                };

                BamlTyPromptAst.encodeDelimited = function encodeDelimited(message, writer) {
                    return this.encode(message, writer && writer.len ? writer.fork() : writer).ldelim();
                };

                BamlTyPromptAst.decode = function decode(reader, length, error, long) {
                    if (!(reader instanceof $Reader))
                        reader = $Reader.create(reader);
                    if (long === undefined)
                        long = 0;
                    if (long > $Reader.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let end = length === undefined ? reader.len : reader.pos + length, message = new $root.baml_bridge.cffi.v1.BamlTyPromptAst();
                    while (reader.pos < end) {
                        let tag = reader.uint32();
                        if (tag === error)
                            break;
                        switch (tag >>> 3) {
                        default:
                            reader.skipType(tag & 7, long);
                            break;
                        }
                    }
                    return message;
                };

                BamlTyPromptAst.decodeDelimited = function decodeDelimited(reader) {
                    if (!(reader instanceof $Reader))
                        reader = new $Reader(reader);
                    return this.decode(reader, reader.uint32());
                };

                BamlTyPromptAst.verify = function verify(message, long) {
                    if (typeof message !== "object" || message === null)
                        return "object expected";
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        return "maximum nesting depth exceeded";
                    return null;
                };

                BamlTyPromptAst.fromObject = function fromObject(object, long) {
                    if (object instanceof $root.baml_bridge.cffi.v1.BamlTyPromptAst)
                        return object;
                    if (!$util.isObject(object))
                        throw TypeError(".baml_bridge.cffi.v1.BamlTyPromptAst: object expected");
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    return new $root.baml_bridge.cffi.v1.BamlTyPromptAst();
                };

                BamlTyPromptAst.toObject = function toObject() {
                    return {};
                };

                BamlTyPromptAst.prototype.toJSON = function toJSON() {
                    return this.constructor.toObject(this, $protobuf.util.toJSONOptions);
                };

                BamlTyPromptAst.getTypeUrl = function getTypeUrl(typeUrlPrefix) {
                    if (typeUrlPrefix === undefined) {
                        typeUrlPrefix = "type.googleapis.com";
                    }
                    return typeUrlPrefix + "/baml_bridge.cffi.v1.BamlTyPromptAst";
                };

                return BamlTyPromptAst;
            })();

            v1.BamlTyTypeVar = (function() {

                function BamlTyTypeVar(properties) {
                    if (properties)
                        for (let keys = Object.keys(properties), i = 0; i < keys.length; ++i)
                            if (properties[keys[i]] != null && keys[i] !== "__proto__")
                                this[keys[i]] = properties[keys[i]];
                }

                BamlTyTypeVar.prototype.name = "";

                BamlTyTypeVar.prototype.index = 0;

                BamlTyTypeVar.create = function create(properties) {
                    return new BamlTyTypeVar(properties);
                };

                BamlTyTypeVar.encode = function encode(message, writer, q) {
                    if (!writer)
                        writer = $Writer.create();
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    if (message.name != null && Object.hasOwnProperty.call(message, "name"))
                        writer.uint32(10).string(message.name);
                    if (message.index != null && Object.hasOwnProperty.call(message, "index"))
                        writer.uint32(16).uint32(message.index);
                    return writer;
                };

                BamlTyTypeVar.encodeDelimited = function encodeDelimited(message, writer) {
                    return this.encode(message, writer && writer.len ? writer.fork() : writer).ldelim();
                };

                BamlTyTypeVar.decode = function decode(reader, length, error, long) {
                    if (!(reader instanceof $Reader))
                        reader = $Reader.create(reader);
                    if (long === undefined)
                        long = 0;
                    if (long > $Reader.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let end = length === undefined ? reader.len : reader.pos + length, message = new $root.baml_bridge.cffi.v1.BamlTyTypeVar();
                    while (reader.pos < end) {
                        let tag = reader.uint32();
                        if (tag === error)
                            break;
                        switch (tag >>> 3) {
                        case 1: {
                                message.name = reader.string();
                                break;
                            }
                        case 2: {
                                message.index = reader.uint32();
                                break;
                            }
                        default:
                            reader.skipType(tag & 7, long);
                            break;
                        }
                    }
                    return message;
                };

                BamlTyTypeVar.decodeDelimited = function decodeDelimited(reader) {
                    if (!(reader instanceof $Reader))
                        reader = new $Reader(reader);
                    return this.decode(reader, reader.uint32());
                };

                BamlTyTypeVar.verify = function verify(message, long) {
                    if (typeof message !== "object" || message === null)
                        return "object expected";
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        return "maximum nesting depth exceeded";
                    if (message.name != null && message.hasOwnProperty("name"))
                        if (!$util.isString(message.name))
                            return "name: string expected";
                    if (message.index != null && message.hasOwnProperty("index"))
                        if (!$util.isInteger(message.index))
                            return "index: integer expected";
                    return null;
                };

                BamlTyTypeVar.fromObject = function fromObject(object, long) {
                    if (object instanceof $root.baml_bridge.cffi.v1.BamlTyTypeVar)
                        return object;
                    if (!$util.isObject(object))
                        throw TypeError(".baml_bridge.cffi.v1.BamlTyTypeVar: object expected");
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let message = new $root.baml_bridge.cffi.v1.BamlTyTypeVar();
                    if (object.name != null)
                        message.name = String(object.name);
                    if (object.index != null)
                        message.index = object.index >>> 0;
                    return message;
                };

                BamlTyTypeVar.toObject = function toObject(message, options, q) {
                    if (!options)
                        options = {};
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    let object = {};
                    if (options.defaults) {
                        object.name = "";
                        object.index = 0;
                    }
                    if (message.name != null && message.hasOwnProperty("name"))
                        object.name = message.name;
                    if (message.index != null && message.hasOwnProperty("index"))
                        object.index = message.index;
                    return object;
                };

                BamlTyTypeVar.prototype.toJSON = function toJSON() {
                    return this.constructor.toObject(this, $protobuf.util.toJSONOptions);
                };

                BamlTyTypeVar.getTypeUrl = function getTypeUrl(typeUrlPrefix) {
                    if (typeUrlPrefix === undefined) {
                        typeUrlPrefix = "type.googleapis.com";
                    }
                    return typeUrlPrefix + "/baml_bridge.cffi.v1.BamlTyTypeVar";
                };

                return BamlTyTypeVar;
            })();

            v1.BamlTyAssociatedTypeProjection = (function() {

                function BamlTyAssociatedTypeProjection(properties) {
                    if (properties)
                        for (let keys = Object.keys(properties), i = 0; i < keys.length; ++i)
                            if (properties[keys[i]] != null && keys[i] !== "__proto__")
                                this[keys[i]] = properties[keys[i]];
                }

                BamlTyAssociatedTypeProjection.prototype.base = null;

                BamlTyAssociatedTypeProjection.prototype["interface"] = null;

                BamlTyAssociatedTypeProjection.prototype.member = "";

                BamlTyAssociatedTypeProjection.create = function create(properties) {
                    return new BamlTyAssociatedTypeProjection(properties);
                };

                BamlTyAssociatedTypeProjection.encode = function encode(message, writer, q) {
                    if (!writer)
                        writer = $Writer.create();
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    if (message.base != null && Object.hasOwnProperty.call(message, "base"))
                        $root.baml_bridge.cffi.v1.BamlTy.encode(message.base, writer.uint32(10).fork(), q + 1).ldelim();
                    if (message["interface"] != null && Object.hasOwnProperty.call(message, "interface"))
                        $root.baml_bridge.cffi.v1.BamlTy.encode(message["interface"], writer.uint32(18).fork(), q + 1).ldelim();
                    if (message.member != null && Object.hasOwnProperty.call(message, "member"))
                        writer.uint32(26).string(message.member);
                    return writer;
                };

                BamlTyAssociatedTypeProjection.encodeDelimited = function encodeDelimited(message, writer) {
                    return this.encode(message, writer && writer.len ? writer.fork() : writer).ldelim();
                };

                BamlTyAssociatedTypeProjection.decode = function decode(reader, length, error, long) {
                    if (!(reader instanceof $Reader))
                        reader = $Reader.create(reader);
                    if (long === undefined)
                        long = 0;
                    if (long > $Reader.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let end = length === undefined ? reader.len : reader.pos + length, message = new $root.baml_bridge.cffi.v1.BamlTyAssociatedTypeProjection();
                    while (reader.pos < end) {
                        let tag = reader.uint32();
                        if (tag === error)
                            break;
                        switch (tag >>> 3) {
                        case 1: {
                                message.base = $root.baml_bridge.cffi.v1.BamlTy.decode(reader, reader.uint32(), undefined, long + 1);
                                break;
                            }
                        case 2: {
                                message["interface"] = $root.baml_bridge.cffi.v1.BamlTy.decode(reader, reader.uint32(), undefined, long + 1);
                                break;
                            }
                        case 3: {
                                message.member = reader.string();
                                break;
                            }
                        default:
                            reader.skipType(tag & 7, long);
                            break;
                        }
                    }
                    return message;
                };

                BamlTyAssociatedTypeProjection.decodeDelimited = function decodeDelimited(reader) {
                    if (!(reader instanceof $Reader))
                        reader = new $Reader(reader);
                    return this.decode(reader, reader.uint32());
                };

                BamlTyAssociatedTypeProjection.verify = function verify(message, long) {
                    if (typeof message !== "object" || message === null)
                        return "object expected";
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        return "maximum nesting depth exceeded";
                    if (message.base != null && message.hasOwnProperty("base")) {
                        let error = $root.baml_bridge.cffi.v1.BamlTy.verify(message.base, long + 1);
                        if (error)
                            return "base." + error;
                    }
                    if (message["interface"] != null && message.hasOwnProperty("interface")) {
                        let error = $root.baml_bridge.cffi.v1.BamlTy.verify(message["interface"], long + 1);
                        if (error)
                            return "interface." + error;
                    }
                    if (message.member != null && message.hasOwnProperty("member"))
                        if (!$util.isString(message.member))
                            return "member: string expected";
                    return null;
                };

                BamlTyAssociatedTypeProjection.fromObject = function fromObject(object, long) {
                    if (object instanceof $root.baml_bridge.cffi.v1.BamlTyAssociatedTypeProjection)
                        return object;
                    if (!$util.isObject(object))
                        throw TypeError(".baml_bridge.cffi.v1.BamlTyAssociatedTypeProjection: object expected");
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let message = new $root.baml_bridge.cffi.v1.BamlTyAssociatedTypeProjection();
                    if (object.base != null) {
                        if (!$util.isObject(object.base))
                            throw TypeError(".baml_bridge.cffi.v1.BamlTyAssociatedTypeProjection.base: object expected");
                        message.base = $root.baml_bridge.cffi.v1.BamlTy.fromObject(object.base, long + 1);
                    }
                    if (object["interface"] != null) {
                        if (!$util.isObject(object["interface"]))
                            throw TypeError(".baml_bridge.cffi.v1.BamlTyAssociatedTypeProjection.interface: object expected");
                        message["interface"] = $root.baml_bridge.cffi.v1.BamlTy.fromObject(object["interface"], long + 1);
                    }
                    if (object.member != null)
                        message.member = String(object.member);
                    return message;
                };

                BamlTyAssociatedTypeProjection.toObject = function toObject(message, options, q) {
                    if (!options)
                        options = {};
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    let object = {};
                    if (options.defaults) {
                        object.base = null;
                        object["interface"] = null;
                        object.member = "";
                    }
                    if (message.base != null && message.hasOwnProperty("base"))
                        object.base = $root.baml_bridge.cffi.v1.BamlTy.toObject(message.base, options, q + 1);
                    if (message["interface"] != null && message.hasOwnProperty("interface"))
                        object["interface"] = $root.baml_bridge.cffi.v1.BamlTy.toObject(message["interface"], options, q + 1);
                    if (message.member != null && message.hasOwnProperty("member"))
                        object.member = message.member;
                    return object;
                };

                BamlTyAssociatedTypeProjection.prototype.toJSON = function toJSON() {
                    return this.constructor.toObject(this, $protobuf.util.toJSONOptions);
                };

                BamlTyAssociatedTypeProjection.getTypeUrl = function getTypeUrl(typeUrlPrefix) {
                    if (typeUrlPrefix === undefined) {
                        typeUrlPrefix = "type.googleapis.com";
                    }
                    return typeUrlPrefix + "/baml_bridge.cffi.v1.BamlTyAssociatedTypeProjection";
                };

                return BamlTyAssociatedTypeProjection;
            })();

            v1.BamlTyNever = (function() {

                function BamlTyNever(properties) {
                    if (properties)
                        for (let keys = Object.keys(properties), i = 0; i < keys.length; ++i)
                            if (properties[keys[i]] != null && keys[i] !== "__proto__")
                                this[keys[i]] = properties[keys[i]];
                }

                BamlTyNever.create = function create(properties) {
                    return new BamlTyNever(properties);
                };

                BamlTyNever.encode = function encode(message, writer, q) {
                    if (!writer)
                        writer = $Writer.create();
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    return writer;
                };

                BamlTyNever.encodeDelimited = function encodeDelimited(message, writer) {
                    return this.encode(message, writer && writer.len ? writer.fork() : writer).ldelim();
                };

                BamlTyNever.decode = function decode(reader, length, error, long) {
                    if (!(reader instanceof $Reader))
                        reader = $Reader.create(reader);
                    if (long === undefined)
                        long = 0;
                    if (long > $Reader.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let end = length === undefined ? reader.len : reader.pos + length, message = new $root.baml_bridge.cffi.v1.BamlTyNever();
                    while (reader.pos < end) {
                        let tag = reader.uint32();
                        if (tag === error)
                            break;
                        switch (tag >>> 3) {
                        default:
                            reader.skipType(tag & 7, long);
                            break;
                        }
                    }
                    return message;
                };

                BamlTyNever.decodeDelimited = function decodeDelimited(reader) {
                    if (!(reader instanceof $Reader))
                        reader = new $Reader(reader);
                    return this.decode(reader, reader.uint32());
                };

                BamlTyNever.verify = function verify(message, long) {
                    if (typeof message !== "object" || message === null)
                        return "object expected";
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        return "maximum nesting depth exceeded";
                    return null;
                };

                BamlTyNever.fromObject = function fromObject(object, long) {
                    if (object instanceof $root.baml_bridge.cffi.v1.BamlTyNever)
                        return object;
                    if (!$util.isObject(object))
                        throw TypeError(".baml_bridge.cffi.v1.BamlTyNever: object expected");
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    return new $root.baml_bridge.cffi.v1.BamlTyNever();
                };

                BamlTyNever.toObject = function toObject() {
                    return {};
                };

                BamlTyNever.prototype.toJSON = function toJSON() {
                    return this.constructor.toObject(this, $protobuf.util.toJSONOptions);
                };

                BamlTyNever.getTypeUrl = function getTypeUrl(typeUrlPrefix) {
                    if (typeUrlPrefix === undefined) {
                        typeUrlPrefix = "type.googleapis.com";
                    }
                    return typeUrlPrefix + "/baml_bridge.cffi.v1.BamlTyNever";
                };

                return BamlTyNever;
            })();

            v1.BamlOutboundResult = (function() {

                function BamlOutboundResult(properties) {
                    if (properties)
                        for (let keys = Object.keys(properties), i = 0; i < keys.length; ++i)
                            if (properties[keys[i]] != null && keys[i] !== "__proto__")
                                this[keys[i]] = properties[keys[i]];
                }

                BamlOutboundResult.prototype.ok = null;

                BamlOutboundResult.prototype.error = null;

                BamlOutboundResult.prototype.panic = null;

                let $oneOfFields;

                Object.defineProperty(BamlOutboundResult.prototype, "result", {
                    get: $util.oneOfGetter($oneOfFields = ["ok", "error", "panic"]),
                    set: $util.oneOfSetter($oneOfFields)
                });

                BamlOutboundResult.create = function create(properties) {
                    return new BamlOutboundResult(properties);
                };

                BamlOutboundResult.encode = function encode(message, writer, q) {
                    if (!writer)
                        writer = $Writer.create();
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    if (message.ok != null && Object.hasOwnProperty.call(message, "ok"))
                        $root.baml_bridge.cffi.v1.BamlOutboundValue.encode(message.ok, writer.uint32(10).fork(), q + 1).ldelim();
                    if (message.error != null && Object.hasOwnProperty.call(message, "error"))
                        $root.baml_bridge.cffi.v1.BamlOutboundError.encode(message.error, writer.uint32(18).fork(), q + 1).ldelim();
                    if (message.panic != null && Object.hasOwnProperty.call(message, "panic"))
                        $root.baml_bridge.cffi.v1.BamlOutboundPanic.encode(message.panic, writer.uint32(26).fork(), q + 1).ldelim();
                    return writer;
                };

                BamlOutboundResult.encodeDelimited = function encodeDelimited(message, writer) {
                    return this.encode(message, writer && writer.len ? writer.fork() : writer).ldelim();
                };

                BamlOutboundResult.decode = function decode(reader, length, error, long) {
                    if (!(reader instanceof $Reader))
                        reader = $Reader.create(reader);
                    if (long === undefined)
                        long = 0;
                    if (long > $Reader.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let end = length === undefined ? reader.len : reader.pos + length, message = new $root.baml_bridge.cffi.v1.BamlOutboundResult();
                    while (reader.pos < end) {
                        let tag = reader.uint32();
                        if (tag === error)
                            break;
                        switch (tag >>> 3) {
                        case 1: {
                                message.ok = $root.baml_bridge.cffi.v1.BamlOutboundValue.decode(reader, reader.uint32(), undefined, long + 1);
                                break;
                            }
                        case 2: {
                                message.error = $root.baml_bridge.cffi.v1.BamlOutboundError.decode(reader, reader.uint32(), undefined, long + 1);
                                break;
                            }
                        case 3: {
                                message.panic = $root.baml_bridge.cffi.v1.BamlOutboundPanic.decode(reader, reader.uint32(), undefined, long + 1);
                                break;
                            }
                        default:
                            reader.skipType(tag & 7, long);
                            break;
                        }
                    }
                    return message;
                };

                BamlOutboundResult.decodeDelimited = function decodeDelimited(reader) {
                    if (!(reader instanceof $Reader))
                        reader = new $Reader(reader);
                    return this.decode(reader, reader.uint32());
                };

                BamlOutboundResult.verify = function verify(message, long) {
                    if (typeof message !== "object" || message === null)
                        return "object expected";
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        return "maximum nesting depth exceeded";
                    let properties = {};
                    if (message.ok != null && message.hasOwnProperty("ok")) {
                        properties.result = 1;
                        {
                            let error = $root.baml_bridge.cffi.v1.BamlOutboundValue.verify(message.ok, long + 1);
                            if (error)
                                return "ok." + error;
                        }
                    }
                    if (message.error != null && message.hasOwnProperty("error")) {
                        if (properties.result === 1)
                            return "result: multiple values";
                        properties.result = 1;
                        {
                            let error = $root.baml_bridge.cffi.v1.BamlOutboundError.verify(message.error, long + 1);
                            if (error)
                                return "error." + error;
                        }
                    }
                    if (message.panic != null && message.hasOwnProperty("panic")) {
                        if (properties.result === 1)
                            return "result: multiple values";
                        properties.result = 1;
                        {
                            let error = $root.baml_bridge.cffi.v1.BamlOutboundPanic.verify(message.panic, long + 1);
                            if (error)
                                return "panic." + error;
                        }
                    }
                    return null;
                };

                BamlOutboundResult.fromObject = function fromObject(object, long) {
                    if (object instanceof $root.baml_bridge.cffi.v1.BamlOutboundResult)
                        return object;
                    if (!$util.isObject(object))
                        throw TypeError(".baml_bridge.cffi.v1.BamlOutboundResult: object expected");
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let message = new $root.baml_bridge.cffi.v1.BamlOutboundResult();
                    if (object.ok != null) {
                        if (!$util.isObject(object.ok))
                            throw TypeError(".baml_bridge.cffi.v1.BamlOutboundResult.ok: object expected");
                        message.ok = $root.baml_bridge.cffi.v1.BamlOutboundValue.fromObject(object.ok, long + 1);
                    }
                    if (object.error != null) {
                        if (!$util.isObject(object.error))
                            throw TypeError(".baml_bridge.cffi.v1.BamlOutboundResult.error: object expected");
                        message.error = $root.baml_bridge.cffi.v1.BamlOutboundError.fromObject(object.error, long + 1);
                    }
                    if (object.panic != null) {
                        if (!$util.isObject(object.panic))
                            throw TypeError(".baml_bridge.cffi.v1.BamlOutboundResult.panic: object expected");
                        message.panic = $root.baml_bridge.cffi.v1.BamlOutboundPanic.fromObject(object.panic, long + 1);
                    }
                    return message;
                };

                BamlOutboundResult.toObject = function toObject(message, options, q) {
                    if (!options)
                        options = {};
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    let object = {};
                    if (message.ok != null && message.hasOwnProperty("ok")) {
                        object.ok = $root.baml_bridge.cffi.v1.BamlOutboundValue.toObject(message.ok, options, q + 1);
                        if (options.oneofs)
                            object.result = "ok";
                    }
                    if (message.error != null && message.hasOwnProperty("error")) {
                        object.error = $root.baml_bridge.cffi.v1.BamlOutboundError.toObject(message.error, options, q + 1);
                        if (options.oneofs)
                            object.result = "error";
                    }
                    if (message.panic != null && message.hasOwnProperty("panic")) {
                        object.panic = $root.baml_bridge.cffi.v1.BamlOutboundPanic.toObject(message.panic, options, q + 1);
                        if (options.oneofs)
                            object.result = "panic";
                    }
                    return object;
                };

                BamlOutboundResult.prototype.toJSON = function toJSON() {
                    return this.constructor.toObject(this, $protobuf.util.toJSONOptions);
                };

                BamlOutboundResult.getTypeUrl = function getTypeUrl(typeUrlPrefix) {
                    if (typeUrlPrefix === undefined) {
                        typeUrlPrefix = "type.googleapis.com";
                    }
                    return typeUrlPrefix + "/baml_bridge.cffi.v1.BamlOutboundResult";
                };

                return BamlOutboundResult;
            })();

            v1.BamlOutboundError = (function() {

                function BamlOutboundError(properties) {
                    this.trace = [];
                    if (properties)
                        for (let keys = Object.keys(properties), i = 0; i < keys.length; ++i)
                            if (properties[keys[i]] != null && keys[i] !== "__proto__")
                                this[keys[i]] = properties[keys[i]];
                }

                BamlOutboundError.prototype.value = null;

                BamlOutboundError.prototype.trace = $util.emptyArray;

                BamlOutboundError.create = function create(properties) {
                    return new BamlOutboundError(properties);
                };

                BamlOutboundError.encode = function encode(message, writer, q) {
                    if (!writer)
                        writer = $Writer.create();
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    if (message.value != null && Object.hasOwnProperty.call(message, "value"))
                        $root.baml_bridge.cffi.v1.BamlOutboundValue.encode(message.value, writer.uint32(10).fork(), q + 1).ldelim();
                    if (message.trace != null && message.trace.length)
                        for (let i = 0; i < message.trace.length; ++i)
                            writer.uint32(18).string(message.trace[i]);
                    return writer;
                };

                BamlOutboundError.encodeDelimited = function encodeDelimited(message, writer) {
                    return this.encode(message, writer && writer.len ? writer.fork() : writer).ldelim();
                };

                BamlOutboundError.decode = function decode(reader, length, error, long) {
                    if (!(reader instanceof $Reader))
                        reader = $Reader.create(reader);
                    if (long === undefined)
                        long = 0;
                    if (long > $Reader.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let end = length === undefined ? reader.len : reader.pos + length, message = new $root.baml_bridge.cffi.v1.BamlOutboundError();
                    while (reader.pos < end) {
                        let tag = reader.uint32();
                        if (tag === error)
                            break;
                        switch (tag >>> 3) {
                        case 1: {
                                message.value = $root.baml_bridge.cffi.v1.BamlOutboundValue.decode(reader, reader.uint32(), undefined, long + 1);
                                break;
                            }
                        case 2: {
                                if (!(message.trace && message.trace.length))
                                    message.trace = [];
                                message.trace.push(reader.string());
                                break;
                            }
                        default:
                            reader.skipType(tag & 7, long);
                            break;
                        }
                    }
                    return message;
                };

                BamlOutboundError.decodeDelimited = function decodeDelimited(reader) {
                    if (!(reader instanceof $Reader))
                        reader = new $Reader(reader);
                    return this.decode(reader, reader.uint32());
                };

                BamlOutboundError.verify = function verify(message, long) {
                    if (typeof message !== "object" || message === null)
                        return "object expected";
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        return "maximum nesting depth exceeded";
                    if (message.value != null && message.hasOwnProperty("value")) {
                        let error = $root.baml_bridge.cffi.v1.BamlOutboundValue.verify(message.value, long + 1);
                        if (error)
                            return "value." + error;
                    }
                    if (message.trace != null && message.hasOwnProperty("trace")) {
                        if (!Array.isArray(message.trace))
                            return "trace: array expected";
                        for (let i = 0; i < message.trace.length; ++i)
                            if (!$util.isString(message.trace[i]))
                                return "trace: string[] expected";
                    }
                    return null;
                };

                BamlOutboundError.fromObject = function fromObject(object, long) {
                    if (object instanceof $root.baml_bridge.cffi.v1.BamlOutboundError)
                        return object;
                    if (!$util.isObject(object))
                        throw TypeError(".baml_bridge.cffi.v1.BamlOutboundError: object expected");
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let message = new $root.baml_bridge.cffi.v1.BamlOutboundError();
                    if (object.value != null) {
                        if (!$util.isObject(object.value))
                            throw TypeError(".baml_bridge.cffi.v1.BamlOutboundError.value: object expected");
                        message.value = $root.baml_bridge.cffi.v1.BamlOutboundValue.fromObject(object.value, long + 1);
                    }
                    if (object.trace) {
                        if (!Array.isArray(object.trace))
                            throw TypeError(".baml_bridge.cffi.v1.BamlOutboundError.trace: array expected");
                        message.trace = [];
                        for (let i = 0; i < object.trace.length; ++i)
                            message.trace[i] = String(object.trace[i]);
                    }
                    return message;
                };

                BamlOutboundError.toObject = function toObject(message, options, q) {
                    if (!options)
                        options = {};
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    let object = {};
                    if (options.arrays || options.defaults)
                        object.trace = [];
                    if (options.defaults)
                        object.value = null;
                    if (message.value != null && message.hasOwnProperty("value"))
                        object.value = $root.baml_bridge.cffi.v1.BamlOutboundValue.toObject(message.value, options, q + 1);
                    if (message.trace && message.trace.length) {
                        object.trace = [];
                        for (let j = 0; j < message.trace.length; ++j)
                            object.trace[j] = message.trace[j];
                    }
                    return object;
                };

                BamlOutboundError.prototype.toJSON = function toJSON() {
                    return this.constructor.toObject(this, $protobuf.util.toJSONOptions);
                };

                BamlOutboundError.getTypeUrl = function getTypeUrl(typeUrlPrefix) {
                    if (typeUrlPrefix === undefined) {
                        typeUrlPrefix = "type.googleapis.com";
                    }
                    return typeUrlPrefix + "/baml_bridge.cffi.v1.BamlOutboundError";
                };

                return BamlOutboundError;
            })();

            v1.BamlOutboundPanic = (function() {

                function BamlOutboundPanic(properties) {
                    this.trace = [];
                    if (properties)
                        for (let keys = Object.keys(properties), i = 0; i < keys.length; ++i)
                            if (properties[keys[i]] != null && keys[i] !== "__proto__")
                                this[keys[i]] = properties[keys[i]];
                }

                BamlOutboundPanic.prototype.value = null;

                BamlOutboundPanic.prototype.trace = $util.emptyArray;

                BamlOutboundPanic.prototype.isExitPanic = false;

                BamlOutboundPanic.prototype.exitCode = $util.Long ? $util.Long.fromBits(0,0,false) : 0;

                BamlOutboundPanic.create = function create(properties) {
                    return new BamlOutboundPanic(properties);
                };

                BamlOutboundPanic.encode = function encode(message, writer, q) {
                    if (!writer)
                        writer = $Writer.create();
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    if (message.value != null && Object.hasOwnProperty.call(message, "value"))
                        $root.baml_bridge.cffi.v1.BamlOutboundValue.encode(message.value, writer.uint32(10).fork(), q + 1).ldelim();
                    if (message.trace != null && message.trace.length)
                        for (let i = 0; i < message.trace.length; ++i)
                            writer.uint32(18).string(message.trace[i]);
                    if (message.isExitPanic != null && Object.hasOwnProperty.call(message, "isExitPanic"))
                        writer.uint32(24).bool(message.isExitPanic);
                    if (message.exitCode != null && Object.hasOwnProperty.call(message, "exitCode"))
                        writer.uint32(32).int64(message.exitCode);
                    return writer;
                };

                BamlOutboundPanic.encodeDelimited = function encodeDelimited(message, writer) {
                    return this.encode(message, writer && writer.len ? writer.fork() : writer).ldelim();
                };

                BamlOutboundPanic.decode = function decode(reader, length, error, long) {
                    if (!(reader instanceof $Reader))
                        reader = $Reader.create(reader);
                    if (long === undefined)
                        long = 0;
                    if (long > $Reader.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let end = length === undefined ? reader.len : reader.pos + length, message = new $root.baml_bridge.cffi.v1.BamlOutboundPanic();
                    while (reader.pos < end) {
                        let tag = reader.uint32();
                        if (tag === error)
                            break;
                        switch (tag >>> 3) {
                        case 1: {
                                message.value = $root.baml_bridge.cffi.v1.BamlOutboundValue.decode(reader, reader.uint32(), undefined, long + 1);
                                break;
                            }
                        case 2: {
                                if (!(message.trace && message.trace.length))
                                    message.trace = [];
                                message.trace.push(reader.string());
                                break;
                            }
                        case 3: {
                                message.isExitPanic = reader.bool();
                                break;
                            }
                        case 4: {
                                message.exitCode = reader.int64();
                                break;
                            }
                        default:
                            reader.skipType(tag & 7, long);
                            break;
                        }
                    }
                    return message;
                };

                BamlOutboundPanic.decodeDelimited = function decodeDelimited(reader) {
                    if (!(reader instanceof $Reader))
                        reader = new $Reader(reader);
                    return this.decode(reader, reader.uint32());
                };

                BamlOutboundPanic.verify = function verify(message, long) {
                    if (typeof message !== "object" || message === null)
                        return "object expected";
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        return "maximum nesting depth exceeded";
                    if (message.value != null && message.hasOwnProperty("value")) {
                        let error = $root.baml_bridge.cffi.v1.BamlOutboundValue.verify(message.value, long + 1);
                        if (error)
                            return "value." + error;
                    }
                    if (message.trace != null && message.hasOwnProperty("trace")) {
                        if (!Array.isArray(message.trace))
                            return "trace: array expected";
                        for (let i = 0; i < message.trace.length; ++i)
                            if (!$util.isString(message.trace[i]))
                                return "trace: string[] expected";
                    }
                    if (message.isExitPanic != null && message.hasOwnProperty("isExitPanic"))
                        if (typeof message.isExitPanic !== "boolean")
                            return "isExitPanic: boolean expected";
                    if (message.exitCode != null && message.hasOwnProperty("exitCode"))
                        if (!$util.isInteger(message.exitCode) && !(message.exitCode && $util.isInteger(message.exitCode.low) && $util.isInteger(message.exitCode.high)))
                            return "exitCode: integer|Long expected";
                    return null;
                };

                BamlOutboundPanic.fromObject = function fromObject(object, long) {
                    if (object instanceof $root.baml_bridge.cffi.v1.BamlOutboundPanic)
                        return object;
                    if (!$util.isObject(object))
                        throw TypeError(".baml_bridge.cffi.v1.BamlOutboundPanic: object expected");
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let message = new $root.baml_bridge.cffi.v1.BamlOutboundPanic();
                    if (object.value != null) {
                        if (!$util.isObject(object.value))
                            throw TypeError(".baml_bridge.cffi.v1.BamlOutboundPanic.value: object expected");
                        message.value = $root.baml_bridge.cffi.v1.BamlOutboundValue.fromObject(object.value, long + 1);
                    }
                    if (object.trace) {
                        if (!Array.isArray(object.trace))
                            throw TypeError(".baml_bridge.cffi.v1.BamlOutboundPanic.trace: array expected");
                        message.trace = [];
                        for (let i = 0; i < object.trace.length; ++i)
                            message.trace[i] = String(object.trace[i]);
                    }
                    if (object.isExitPanic != null)
                        message.isExitPanic = Boolean(object.isExitPanic);
                    if (object.exitCode != null)
                        if ($util.Long)
                            message.exitCode = $util.Long.fromValue(object.exitCode, false);
                        else if (typeof object.exitCode === "string")
                            message.exitCode = parseInt(object.exitCode, 10);
                        else if (typeof object.exitCode === "number")
                            message.exitCode = object.exitCode;
                        else if (typeof object.exitCode === "object")
                            message.exitCode = new $util.LongBits(object.exitCode.low >>> 0, object.exitCode.high >>> 0).toNumber();
                    return message;
                };

                BamlOutboundPanic.toObject = function toObject(message, options, q) {
                    if (!options)
                        options = {};
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    let object = {};
                    if (options.arrays || options.defaults)
                        object.trace = [];
                    if (options.defaults) {
                        object.value = null;
                        object.isExitPanic = false;
                        if ($util.Long) {
                            let long = new $util.Long(0, 0, false);
                            object.exitCode = options.longs === String ? long.toString() : options.longs === Number ? long.toNumber() : typeof BigInt !== "undefined" && options.longs === BigInt ? long.toBigInt() : long;
                        } else
                            object.exitCode = options.longs === String ? "0" : typeof BigInt !== "undefined" && options.longs === BigInt ? BigInt("0") : 0;
                    }
                    if (message.value != null && message.hasOwnProperty("value"))
                        object.value = $root.baml_bridge.cffi.v1.BamlOutboundValue.toObject(message.value, options, q + 1);
                    if (message.trace && message.trace.length) {
                        object.trace = [];
                        for (let j = 0; j < message.trace.length; ++j)
                            object.trace[j] = message.trace[j];
                    }
                    if (message.isExitPanic != null && message.hasOwnProperty("isExitPanic"))
                        object.isExitPanic = message.isExitPanic;
                    if (message.exitCode != null && message.hasOwnProperty("exitCode"))
                        if (typeof BigInt !== "undefined" && options.longs === BigInt)
                            object.exitCode = typeof message.exitCode === "number" ? BigInt(message.exitCode) : $util.Long.fromBits(message.exitCode.low >>> 0, message.exitCode.high >>> 0, false).toBigInt();
                        else if (typeof message.exitCode === "number")
                            object.exitCode = options.longs === String ? String(message.exitCode) : message.exitCode;
                        else
                            object.exitCode = options.longs === String ? $util.Long.prototype.toString.call(message.exitCode) : options.longs === Number ? new $util.LongBits(message.exitCode.low >>> 0, message.exitCode.high >>> 0).toNumber() : message.exitCode;
                    return object;
                };

                BamlOutboundPanic.prototype.toJSON = function toJSON() {
                    return this.constructor.toObject(this, $protobuf.util.toJSONOptions);
                };

                BamlOutboundPanic.getTypeUrl = function getTypeUrl(typeUrlPrefix) {
                    if (typeUrlPrefix === undefined) {
                        typeUrlPrefix = "type.googleapis.com";
                    }
                    return typeUrlPrefix + "/baml_bridge.cffi.v1.BamlOutboundPanic";
                };

                return BamlOutboundPanic;
            })();

            v1.BamlOutboundValue = (function() {

                function BamlOutboundValue(properties) {
                    if (properties)
                        for (let keys = Object.keys(properties), i = 0; i < keys.length; ++i)
                            if (properties[keys[i]] != null && keys[i] !== "__proto__")
                                this[keys[i]] = properties[keys[i]];
                }

                BamlOutboundValue.prototype.nullValue = null;

                BamlOutboundValue.prototype.stringValue = null;

                BamlOutboundValue.prototype.intValue = null;

                BamlOutboundValue.prototype.floatValue = null;

                BamlOutboundValue.prototype.boolValue = null;

                BamlOutboundValue.prototype.classValue = null;

                BamlOutboundValue.prototype.enumValue = null;

                BamlOutboundValue.prototype.literalValue = null;

                BamlOutboundValue.prototype.listValue = null;

                BamlOutboundValue.prototype.mapValue = null;

                BamlOutboundValue.prototype.unionVariantValue = null;

                BamlOutboundValue.prototype.handleValue = null;

                BamlOutboundValue.prototype.mediaValue = null;

                BamlOutboundValue.prototype.promptAstValue = null;

                BamlOutboundValue.prototype.uint8arrayValue = null;

                BamlOutboundValue.prototype.bigintValue = null;

                BamlOutboundValue.prototype.tyValue = null;

                BamlOutboundValue.prototype.tupleValue = null;

                let $oneOfFields;

                Object.defineProperty(BamlOutboundValue.prototype, "value", {
                    get: $util.oneOfGetter($oneOfFields = ["nullValue", "stringValue", "intValue", "floatValue", "boolValue", "classValue", "enumValue", "literalValue", "listValue", "mapValue", "unionVariantValue", "handleValue", "mediaValue", "promptAstValue", "uint8arrayValue", "bigintValue", "tyValue", "tupleValue"]),
                    set: $util.oneOfSetter($oneOfFields)
                });

                BamlOutboundValue.create = function create(properties) {
                    return new BamlOutboundValue(properties);
                };

                BamlOutboundValue.encode = function encode(message, writer, q) {
                    if (!writer)
                        writer = $Writer.create();
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    if (message.nullValue != null && Object.hasOwnProperty.call(message, "nullValue"))
                        $root.baml_bridge.cffi.v1.BamlValueNull.encode(message.nullValue, writer.uint32(18).fork(), q + 1).ldelim();
                    if (message.stringValue != null && Object.hasOwnProperty.call(message, "stringValue"))
                        writer.uint32(26).string(message.stringValue);
                    if (message.intValue != null && Object.hasOwnProperty.call(message, "intValue"))
                        writer.uint32(32).int64(message.intValue);
                    if (message.floatValue != null && Object.hasOwnProperty.call(message, "floatValue"))
                        writer.uint32(41).double(message.floatValue);
                    if (message.boolValue != null && Object.hasOwnProperty.call(message, "boolValue"))
                        writer.uint32(48).bool(message.boolValue);
                    if (message.classValue != null && Object.hasOwnProperty.call(message, "classValue"))
                        $root.baml_bridge.cffi.v1.BamlValueClass.encode(message.classValue, writer.uint32(58).fork(), q + 1).ldelim();
                    if (message.enumValue != null && Object.hasOwnProperty.call(message, "enumValue"))
                        $root.baml_bridge.cffi.v1.BamlValueEnum.encode(message.enumValue, writer.uint32(66).fork(), q + 1).ldelim();
                    if (message.literalValue != null && Object.hasOwnProperty.call(message, "literalValue"))
                        $root.baml_bridge.cffi.v1.BamlLiteralValue.encode(message.literalValue, writer.uint32(74).fork(), q + 1).ldelim();
                    if (message.listValue != null && Object.hasOwnProperty.call(message, "listValue"))
                        $root.baml_bridge.cffi.v1.BamlValueList.encode(message.listValue, writer.uint32(90).fork(), q + 1).ldelim();
                    if (message.mapValue != null && Object.hasOwnProperty.call(message, "mapValue"))
                        $root.baml_bridge.cffi.v1.BamlValueMap.encode(message.mapValue, writer.uint32(98).fork(), q + 1).ldelim();
                    if (message.unionVariantValue != null && Object.hasOwnProperty.call(message, "unionVariantValue"))
                        $root.baml_bridge.cffi.v1.BamlValueUnionVariant.encode(message.unionVariantValue, writer.uint32(106).fork(), q + 1).ldelim();
                    if (message.handleValue != null && Object.hasOwnProperty.call(message, "handleValue"))
                        $root.baml_bridge.cffi.v1.BamlOutboundHandle.encode(message.handleValue, writer.uint32(130).fork(), q + 1).ldelim();
                    if (message.mediaValue != null && Object.hasOwnProperty.call(message, "mediaValue"))
                        $root.baml_bridge.cffi.v1.BamlValueMedia.encode(message.mediaValue, writer.uint32(138).fork(), q + 1).ldelim();
                    if (message.promptAstValue != null && Object.hasOwnProperty.call(message, "promptAstValue"))
                        $root.baml_bridge.cffi.v1.BamlValuePromptAst.encode(message.promptAstValue, writer.uint32(146).fork(), q + 1).ldelim();
                    if (message.uint8arrayValue != null && Object.hasOwnProperty.call(message, "uint8arrayValue"))
                        writer.uint32(154).bytes(message.uint8arrayValue);
                    if (message.bigintValue != null && Object.hasOwnProperty.call(message, "bigintValue"))
                        writer.uint32(162).string(message.bigintValue);
                    if (message.tyValue != null && Object.hasOwnProperty.call(message, "tyValue"))
                        $root.baml_bridge.cffi.v1.BamlTy.encode(message.tyValue, writer.uint32(170).fork(), q + 1).ldelim();
                    if (message.tupleValue != null && Object.hasOwnProperty.call(message, "tupleValue"))
                        $root.baml_bridge.cffi.v1.BamlValueTuple.encode(message.tupleValue, writer.uint32(186).fork(), q + 1).ldelim();
                    return writer;
                };

                BamlOutboundValue.encodeDelimited = function encodeDelimited(message, writer) {
                    return this.encode(message, writer && writer.len ? writer.fork() : writer).ldelim();
                };

                BamlOutboundValue.decode = function decode(reader, length, error, long) {
                    if (!(reader instanceof $Reader))
                        reader = $Reader.create(reader);
                    if (long === undefined)
                        long = 0;
                    if (long > $Reader.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let end = length === undefined ? reader.len : reader.pos + length, message = new $root.baml_bridge.cffi.v1.BamlOutboundValue();
                    while (reader.pos < end) {
                        let tag = reader.uint32();
                        if (tag === error)
                            break;
                        switch (tag >>> 3) {
                        case 2: {
                                message.nullValue = $root.baml_bridge.cffi.v1.BamlValueNull.decode(reader, reader.uint32(), undefined, long + 1);
                                break;
                            }
                        case 3: {
                                message.stringValue = reader.string();
                                break;
                            }
                        case 4: {
                                message.intValue = reader.int64();
                                break;
                            }
                        case 5: {
                                message.floatValue = reader.double();
                                break;
                            }
                        case 6: {
                                message.boolValue = reader.bool();
                                break;
                            }
                        case 7: {
                                message.classValue = $root.baml_bridge.cffi.v1.BamlValueClass.decode(reader, reader.uint32(), undefined, long + 1);
                                break;
                            }
                        case 8: {
                                message.enumValue = $root.baml_bridge.cffi.v1.BamlValueEnum.decode(reader, reader.uint32(), undefined, long + 1);
                                break;
                            }
                        case 9: {
                                message.literalValue = $root.baml_bridge.cffi.v1.BamlLiteralValue.decode(reader, reader.uint32(), undefined, long + 1);
                                break;
                            }
                        case 11: {
                                message.listValue = $root.baml_bridge.cffi.v1.BamlValueList.decode(reader, reader.uint32(), undefined, long + 1);
                                break;
                            }
                        case 12: {
                                message.mapValue = $root.baml_bridge.cffi.v1.BamlValueMap.decode(reader, reader.uint32(), undefined, long + 1);
                                break;
                            }
                        case 13: {
                                message.unionVariantValue = $root.baml_bridge.cffi.v1.BamlValueUnionVariant.decode(reader, reader.uint32(), undefined, long + 1);
                                break;
                            }
                        case 16: {
                                message.handleValue = $root.baml_bridge.cffi.v1.BamlOutboundHandle.decode(reader, reader.uint32(), undefined, long + 1);
                                break;
                            }
                        case 17: {
                                message.mediaValue = $root.baml_bridge.cffi.v1.BamlValueMedia.decode(reader, reader.uint32(), undefined, long + 1);
                                break;
                            }
                        case 18: {
                                message.promptAstValue = $root.baml_bridge.cffi.v1.BamlValuePromptAst.decode(reader, reader.uint32(), undefined, long + 1);
                                break;
                            }
                        case 19: {
                                message.uint8arrayValue = reader.bytes();
                                break;
                            }
                        case 20: {
                                message.bigintValue = reader.string();
                                break;
                            }
                        case 21: {
                                message.tyValue = $root.baml_bridge.cffi.v1.BamlTy.decode(reader, reader.uint32(), undefined, long + 1);
                                break;
                            }
                        case 23: {
                                message.tupleValue = $root.baml_bridge.cffi.v1.BamlValueTuple.decode(reader, reader.uint32(), undefined, long + 1);
                                break;
                            }
                        default:
                            reader.skipType(tag & 7, long);
                            break;
                        }
                    }
                    return message;
                };

                BamlOutboundValue.decodeDelimited = function decodeDelimited(reader) {
                    if (!(reader instanceof $Reader))
                        reader = new $Reader(reader);
                    return this.decode(reader, reader.uint32());
                };

                BamlOutboundValue.verify = function verify(message, long) {
                    if (typeof message !== "object" || message === null)
                        return "object expected";
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        return "maximum nesting depth exceeded";
                    let properties = {};
                    if (message.nullValue != null && message.hasOwnProperty("nullValue")) {
                        properties.value = 1;
                        {
                            let error = $root.baml_bridge.cffi.v1.BamlValueNull.verify(message.nullValue, long + 1);
                            if (error)
                                return "nullValue." + error;
                        }
                    }
                    if (message.stringValue != null && message.hasOwnProperty("stringValue")) {
                        if (properties.value === 1)
                            return "value: multiple values";
                        properties.value = 1;
                        if (!$util.isString(message.stringValue))
                            return "stringValue: string expected";
                    }
                    if (message.intValue != null && message.hasOwnProperty("intValue")) {
                        if (properties.value === 1)
                            return "value: multiple values";
                        properties.value = 1;
                        if (!$util.isInteger(message.intValue) && !(message.intValue && $util.isInteger(message.intValue.low) && $util.isInteger(message.intValue.high)))
                            return "intValue: integer|Long expected";
                    }
                    if (message.floatValue != null && message.hasOwnProperty("floatValue")) {
                        if (properties.value === 1)
                            return "value: multiple values";
                        properties.value = 1;
                        if (typeof message.floatValue !== "number")
                            return "floatValue: number expected";
                    }
                    if (message.boolValue != null && message.hasOwnProperty("boolValue")) {
                        if (properties.value === 1)
                            return "value: multiple values";
                        properties.value = 1;
                        if (typeof message.boolValue !== "boolean")
                            return "boolValue: boolean expected";
                    }
                    if (message.classValue != null && message.hasOwnProperty("classValue")) {
                        if (properties.value === 1)
                            return "value: multiple values";
                        properties.value = 1;
                        {
                            let error = $root.baml_bridge.cffi.v1.BamlValueClass.verify(message.classValue, long + 1);
                            if (error)
                                return "classValue." + error;
                        }
                    }
                    if (message.enumValue != null && message.hasOwnProperty("enumValue")) {
                        if (properties.value === 1)
                            return "value: multiple values";
                        properties.value = 1;
                        {
                            let error = $root.baml_bridge.cffi.v1.BamlValueEnum.verify(message.enumValue, long + 1);
                            if (error)
                                return "enumValue." + error;
                        }
                    }
                    if (message.literalValue != null && message.hasOwnProperty("literalValue")) {
                        if (properties.value === 1)
                            return "value: multiple values";
                        properties.value = 1;
                        {
                            let error = $root.baml_bridge.cffi.v1.BamlLiteralValue.verify(message.literalValue, long + 1);
                            if (error)
                                return "literalValue." + error;
                        }
                    }
                    if (message.listValue != null && message.hasOwnProperty("listValue")) {
                        if (properties.value === 1)
                            return "value: multiple values";
                        properties.value = 1;
                        {
                            let error = $root.baml_bridge.cffi.v1.BamlValueList.verify(message.listValue, long + 1);
                            if (error)
                                return "listValue." + error;
                        }
                    }
                    if (message.mapValue != null && message.hasOwnProperty("mapValue")) {
                        if (properties.value === 1)
                            return "value: multiple values";
                        properties.value = 1;
                        {
                            let error = $root.baml_bridge.cffi.v1.BamlValueMap.verify(message.mapValue, long + 1);
                            if (error)
                                return "mapValue." + error;
                        }
                    }
                    if (message.unionVariantValue != null && message.hasOwnProperty("unionVariantValue")) {
                        if (properties.value === 1)
                            return "value: multiple values";
                        properties.value = 1;
                        {
                            let error = $root.baml_bridge.cffi.v1.BamlValueUnionVariant.verify(message.unionVariantValue, long + 1);
                            if (error)
                                return "unionVariantValue." + error;
                        }
                    }
                    if (message.handleValue != null && message.hasOwnProperty("handleValue")) {
                        if (properties.value === 1)
                            return "value: multiple values";
                        properties.value = 1;
                        {
                            let error = $root.baml_bridge.cffi.v1.BamlOutboundHandle.verify(message.handleValue, long + 1);
                            if (error)
                                return "handleValue." + error;
                        }
                    }
                    if (message.mediaValue != null && message.hasOwnProperty("mediaValue")) {
                        if (properties.value === 1)
                            return "value: multiple values";
                        properties.value = 1;
                        {
                            let error = $root.baml_bridge.cffi.v1.BamlValueMedia.verify(message.mediaValue, long + 1);
                            if (error)
                                return "mediaValue." + error;
                        }
                    }
                    if (message.promptAstValue != null && message.hasOwnProperty("promptAstValue")) {
                        if (properties.value === 1)
                            return "value: multiple values";
                        properties.value = 1;
                        {
                            let error = $root.baml_bridge.cffi.v1.BamlValuePromptAst.verify(message.promptAstValue, long + 1);
                            if (error)
                                return "promptAstValue." + error;
                        }
                    }
                    if (message.uint8arrayValue != null && message.hasOwnProperty("uint8arrayValue")) {
                        if (properties.value === 1)
                            return "value: multiple values";
                        properties.value = 1;
                        if (!(message.uint8arrayValue && typeof message.uint8arrayValue.length === "number" || $util.isString(message.uint8arrayValue)))
                            return "uint8arrayValue: buffer expected";
                    }
                    if (message.bigintValue != null && message.hasOwnProperty("bigintValue")) {
                        if (properties.value === 1)
                            return "value: multiple values";
                        properties.value = 1;
                        if (!$util.isString(message.bigintValue))
                            return "bigintValue: string expected";
                    }
                    if (message.tyValue != null && message.hasOwnProperty("tyValue")) {
                        if (properties.value === 1)
                            return "value: multiple values";
                        properties.value = 1;
                        {
                            let error = $root.baml_bridge.cffi.v1.BamlTy.verify(message.tyValue, long + 1);
                            if (error)
                                return "tyValue." + error;
                        }
                    }
                    if (message.tupleValue != null && message.hasOwnProperty("tupleValue")) {
                        if (properties.value === 1)
                            return "value: multiple values";
                        properties.value = 1;
                        {
                            let error = $root.baml_bridge.cffi.v1.BamlValueTuple.verify(message.tupleValue, long + 1);
                            if (error)
                                return "tupleValue." + error;
                        }
                    }
                    return null;
                };

                BamlOutboundValue.fromObject = function fromObject(object, long) {
                    if (object instanceof $root.baml_bridge.cffi.v1.BamlOutboundValue)
                        return object;
                    if (!$util.isObject(object))
                        throw TypeError(".baml_bridge.cffi.v1.BamlOutboundValue: object expected");
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let message = new $root.baml_bridge.cffi.v1.BamlOutboundValue();
                    if (object.nullValue != null) {
                        if (!$util.isObject(object.nullValue))
                            throw TypeError(".baml_bridge.cffi.v1.BamlOutboundValue.nullValue: object expected");
                        message.nullValue = $root.baml_bridge.cffi.v1.BamlValueNull.fromObject(object.nullValue, long + 1);
                    }
                    if (object.stringValue != null)
                        message.stringValue = String(object.stringValue);
                    if (object.intValue != null)
                        if ($util.Long)
                            message.intValue = $util.Long.fromValue(object.intValue, false);
                        else if (typeof object.intValue === "string")
                            message.intValue = parseInt(object.intValue, 10);
                        else if (typeof object.intValue === "number")
                            message.intValue = object.intValue;
                        else if (typeof object.intValue === "object")
                            message.intValue = new $util.LongBits(object.intValue.low >>> 0, object.intValue.high >>> 0).toNumber();
                    if (object.floatValue != null)
                        message.floatValue = Number(object.floatValue);
                    if (object.boolValue != null)
                        message.boolValue = Boolean(object.boolValue);
                    if (object.classValue != null) {
                        if (!$util.isObject(object.classValue))
                            throw TypeError(".baml_bridge.cffi.v1.BamlOutboundValue.classValue: object expected");
                        message.classValue = $root.baml_bridge.cffi.v1.BamlValueClass.fromObject(object.classValue, long + 1);
                    }
                    if (object.enumValue != null) {
                        if (!$util.isObject(object.enumValue))
                            throw TypeError(".baml_bridge.cffi.v1.BamlOutboundValue.enumValue: object expected");
                        message.enumValue = $root.baml_bridge.cffi.v1.BamlValueEnum.fromObject(object.enumValue, long + 1);
                    }
                    if (object.literalValue != null) {
                        if (!$util.isObject(object.literalValue))
                            throw TypeError(".baml_bridge.cffi.v1.BamlOutboundValue.literalValue: object expected");
                        message.literalValue = $root.baml_bridge.cffi.v1.BamlLiteralValue.fromObject(object.literalValue, long + 1);
                    }
                    if (object.listValue != null) {
                        if (!$util.isObject(object.listValue))
                            throw TypeError(".baml_bridge.cffi.v1.BamlOutboundValue.listValue: object expected");
                        message.listValue = $root.baml_bridge.cffi.v1.BamlValueList.fromObject(object.listValue, long + 1);
                    }
                    if (object.mapValue != null) {
                        if (!$util.isObject(object.mapValue))
                            throw TypeError(".baml_bridge.cffi.v1.BamlOutboundValue.mapValue: object expected");
                        message.mapValue = $root.baml_bridge.cffi.v1.BamlValueMap.fromObject(object.mapValue, long + 1);
                    }
                    if (object.unionVariantValue != null) {
                        if (!$util.isObject(object.unionVariantValue))
                            throw TypeError(".baml_bridge.cffi.v1.BamlOutboundValue.unionVariantValue: object expected");
                        message.unionVariantValue = $root.baml_bridge.cffi.v1.BamlValueUnionVariant.fromObject(object.unionVariantValue, long + 1);
                    }
                    if (object.handleValue != null) {
                        if (!$util.isObject(object.handleValue))
                            throw TypeError(".baml_bridge.cffi.v1.BamlOutboundValue.handleValue: object expected");
                        message.handleValue = $root.baml_bridge.cffi.v1.BamlOutboundHandle.fromObject(object.handleValue, long + 1);
                    }
                    if (object.mediaValue != null) {
                        if (!$util.isObject(object.mediaValue))
                            throw TypeError(".baml_bridge.cffi.v1.BamlOutboundValue.mediaValue: object expected");
                        message.mediaValue = $root.baml_bridge.cffi.v1.BamlValueMedia.fromObject(object.mediaValue, long + 1);
                    }
                    if (object.promptAstValue != null) {
                        if (!$util.isObject(object.promptAstValue))
                            throw TypeError(".baml_bridge.cffi.v1.BamlOutboundValue.promptAstValue: object expected");
                        message.promptAstValue = $root.baml_bridge.cffi.v1.BamlValuePromptAst.fromObject(object.promptAstValue, long + 1);
                    }
                    if (object.uint8arrayValue != null)
                        if (typeof object.uint8arrayValue === "string")
                            $util.base64.decode(object.uint8arrayValue, message.uint8arrayValue = $util.newBuffer($util.base64.length(object.uint8arrayValue)), 0);
                        else if (object.uint8arrayValue.length >= 0)
                            message.uint8arrayValue = object.uint8arrayValue;
                    if (object.bigintValue != null)
                        message.bigintValue = String(object.bigintValue);
                    if (object.tyValue != null) {
                        if (!$util.isObject(object.tyValue))
                            throw TypeError(".baml_bridge.cffi.v1.BamlOutboundValue.tyValue: object expected");
                        message.tyValue = $root.baml_bridge.cffi.v1.BamlTy.fromObject(object.tyValue, long + 1);
                    }
                    if (object.tupleValue != null) {
                        if (!$util.isObject(object.tupleValue))
                            throw TypeError(".baml_bridge.cffi.v1.BamlOutboundValue.tupleValue: object expected");
                        message.tupleValue = $root.baml_bridge.cffi.v1.BamlValueTuple.fromObject(object.tupleValue, long + 1);
                    }
                    return message;
                };

                BamlOutboundValue.toObject = function toObject(message, options, q) {
                    if (!options)
                        options = {};
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    let object = {};
                    if (message.nullValue != null && message.hasOwnProperty("nullValue")) {
                        object.nullValue = $root.baml_bridge.cffi.v1.BamlValueNull.toObject(message.nullValue, options, q + 1);
                        if (options.oneofs)
                            object.value = "nullValue";
                    }
                    if (message.stringValue != null && message.hasOwnProperty("stringValue")) {
                        object.stringValue = message.stringValue;
                        if (options.oneofs)
                            object.value = "stringValue";
                    }
                    if (message.intValue != null && message.hasOwnProperty("intValue")) {
                        if (typeof BigInt !== "undefined" && options.longs === BigInt)
                            object.intValue = typeof message.intValue === "number" ? BigInt(message.intValue) : $util.Long.fromBits(message.intValue.low >>> 0, message.intValue.high >>> 0, false).toBigInt();
                        else if (typeof message.intValue === "number")
                            object.intValue = options.longs === String ? String(message.intValue) : message.intValue;
                        else
                            object.intValue = options.longs === String ? $util.Long.prototype.toString.call(message.intValue) : options.longs === Number ? new $util.LongBits(message.intValue.low >>> 0, message.intValue.high >>> 0).toNumber() : message.intValue;
                        if (options.oneofs)
                            object.value = "intValue";
                    }
                    if (message.floatValue != null && message.hasOwnProperty("floatValue")) {
                        object.floatValue = options.json && !isFinite(message.floatValue) ? String(message.floatValue) : message.floatValue;
                        if (options.oneofs)
                            object.value = "floatValue";
                    }
                    if (message.boolValue != null && message.hasOwnProperty("boolValue")) {
                        object.boolValue = message.boolValue;
                        if (options.oneofs)
                            object.value = "boolValue";
                    }
                    if (message.classValue != null && message.hasOwnProperty("classValue")) {
                        object.classValue = $root.baml_bridge.cffi.v1.BamlValueClass.toObject(message.classValue, options, q + 1);
                        if (options.oneofs)
                            object.value = "classValue";
                    }
                    if (message.enumValue != null && message.hasOwnProperty("enumValue")) {
                        object.enumValue = $root.baml_bridge.cffi.v1.BamlValueEnum.toObject(message.enumValue, options, q + 1);
                        if (options.oneofs)
                            object.value = "enumValue";
                    }
                    if (message.literalValue != null && message.hasOwnProperty("literalValue")) {
                        object.literalValue = $root.baml_bridge.cffi.v1.BamlLiteralValue.toObject(message.literalValue, options, q + 1);
                        if (options.oneofs)
                            object.value = "literalValue";
                    }
                    if (message.listValue != null && message.hasOwnProperty("listValue")) {
                        object.listValue = $root.baml_bridge.cffi.v1.BamlValueList.toObject(message.listValue, options, q + 1);
                        if (options.oneofs)
                            object.value = "listValue";
                    }
                    if (message.mapValue != null && message.hasOwnProperty("mapValue")) {
                        object.mapValue = $root.baml_bridge.cffi.v1.BamlValueMap.toObject(message.mapValue, options, q + 1);
                        if (options.oneofs)
                            object.value = "mapValue";
                    }
                    if (message.unionVariantValue != null && message.hasOwnProperty("unionVariantValue")) {
                        object.unionVariantValue = $root.baml_bridge.cffi.v1.BamlValueUnionVariant.toObject(message.unionVariantValue, options, q + 1);
                        if (options.oneofs)
                            object.value = "unionVariantValue";
                    }
                    if (message.handleValue != null && message.hasOwnProperty("handleValue")) {
                        object.handleValue = $root.baml_bridge.cffi.v1.BamlOutboundHandle.toObject(message.handleValue, options, q + 1);
                        if (options.oneofs)
                            object.value = "handleValue";
                    }
                    if (message.mediaValue != null && message.hasOwnProperty("mediaValue")) {
                        object.mediaValue = $root.baml_bridge.cffi.v1.BamlValueMedia.toObject(message.mediaValue, options, q + 1);
                        if (options.oneofs)
                            object.value = "mediaValue";
                    }
                    if (message.promptAstValue != null && message.hasOwnProperty("promptAstValue")) {
                        object.promptAstValue = $root.baml_bridge.cffi.v1.BamlValuePromptAst.toObject(message.promptAstValue, options, q + 1);
                        if (options.oneofs)
                            object.value = "promptAstValue";
                    }
                    if (message.uint8arrayValue != null && message.hasOwnProperty("uint8arrayValue")) {
                        object.uint8arrayValue = options.bytes === String ? $util.base64.encode(message.uint8arrayValue, 0, message.uint8arrayValue.length) : options.bytes === Array ? Array.prototype.slice.call(message.uint8arrayValue) : message.uint8arrayValue;
                        if (options.oneofs)
                            object.value = "uint8arrayValue";
                    }
                    if (message.bigintValue != null && message.hasOwnProperty("bigintValue")) {
                        object.bigintValue = message.bigintValue;
                        if (options.oneofs)
                            object.value = "bigintValue";
                    }
                    if (message.tyValue != null && message.hasOwnProperty("tyValue")) {
                        object.tyValue = $root.baml_bridge.cffi.v1.BamlTy.toObject(message.tyValue, options, q + 1);
                        if (options.oneofs)
                            object.value = "tyValue";
                    }
                    if (message.tupleValue != null && message.hasOwnProperty("tupleValue")) {
                        object.tupleValue = $root.baml_bridge.cffi.v1.BamlValueTuple.toObject(message.tupleValue, options, q + 1);
                        if (options.oneofs)
                            object.value = "tupleValue";
                    }
                    return object;
                };

                BamlOutboundValue.prototype.toJSON = function toJSON() {
                    return this.constructor.toObject(this, $protobuf.util.toJSONOptions);
                };

                BamlOutboundValue.getTypeUrl = function getTypeUrl(typeUrlPrefix) {
                    if (typeUrlPrefix === undefined) {
                        typeUrlPrefix = "type.googleapis.com";
                    }
                    return typeUrlPrefix + "/baml_bridge.cffi.v1.BamlOutboundValue";
                };

                return BamlOutboundValue;
            })();

            v1.BamlOutboundHandle = (function() {

                function BamlOutboundHandle(properties) {
                    if (properties)
                        for (let keys = Object.keys(properties), i = 0; i < keys.length; ++i)
                            if (properties[keys[i]] != null && keys[i] !== "__proto__")
                                this[keys[i]] = properties[keys[i]];
                }

                BamlOutboundHandle.prototype.key = $util.Long ? $util.Long.fromBits(0,0,true) : 0;

                BamlOutboundHandle.prototype.handleType = 0;

                BamlOutboundHandle.prototype.ty = null;

                BamlOutboundHandle.prototype.pin = $util.Long ? $util.Long.fromBits(0,0,true) : 0;

                BamlOutboundHandle.create = function create(properties) {
                    return new BamlOutboundHandle(properties);
                };

                BamlOutboundHandle.encode = function encode(message, writer, q) {
                    if (!writer)
                        writer = $Writer.create();
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    if (message.key != null && Object.hasOwnProperty.call(message, "key"))
                        writer.uint32(8).uint64(message.key);
                    if (message.handleType != null && Object.hasOwnProperty.call(message, "handleType"))
                        writer.uint32(16).int32(message.handleType);
                    if (message.ty != null && Object.hasOwnProperty.call(message, "ty"))
                        $root.baml_bridge.cffi.v1.BamlTy.encode(message.ty, writer.uint32(26).fork(), q + 1).ldelim();
                    if (message.pin != null && Object.hasOwnProperty.call(message, "pin"))
                        writer.uint32(32).uint64(message.pin);
                    return writer;
                };

                BamlOutboundHandle.encodeDelimited = function encodeDelimited(message, writer) {
                    return this.encode(message, writer && writer.len ? writer.fork() : writer).ldelim();
                };

                BamlOutboundHandle.decode = function decode(reader, length, error, long) {
                    if (!(reader instanceof $Reader))
                        reader = $Reader.create(reader);
                    if (long === undefined)
                        long = 0;
                    if (long > $Reader.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let end = length === undefined ? reader.len : reader.pos + length, message = new $root.baml_bridge.cffi.v1.BamlOutboundHandle();
                    while (reader.pos < end) {
                        let tag = reader.uint32();
                        if (tag === error)
                            break;
                        switch (tag >>> 3) {
                        case 1: {
                                message.key = reader.uint64();
                                break;
                            }
                        case 2: {
                                message.handleType = reader.int32();
                                break;
                            }
                        case 3: {
                                message.ty = $root.baml_bridge.cffi.v1.BamlTy.decode(reader, reader.uint32(), undefined, long + 1);
                                break;
                            }
                        case 4: {
                                message.pin = reader.uint64();
                                break;
                            }
                        default:
                            reader.skipType(tag & 7, long);
                            break;
                        }
                    }
                    return message;
                };

                BamlOutboundHandle.decodeDelimited = function decodeDelimited(reader) {
                    if (!(reader instanceof $Reader))
                        reader = new $Reader(reader);
                    return this.decode(reader, reader.uint32());
                };

                BamlOutboundHandle.verify = function verify(message, long) {
                    if (typeof message !== "object" || message === null)
                        return "object expected";
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        return "maximum nesting depth exceeded";
                    if (message.key != null && message.hasOwnProperty("key"))
                        if (!$util.isInteger(message.key) && !(message.key && $util.isInteger(message.key.low) && $util.isInteger(message.key.high)))
                            return "key: integer|Long expected";
                    if (message.handleType != null && message.hasOwnProperty("handleType"))
                        switch (message.handleType) {
                        default:
                            return "handleType: enum value expected";
                        case 0:
                        case 2:
                        case 5:
                        case 6:
                        case 7:
                        case 8:
                        case 9:
                        case 11:
                        case 14:
                        case 15:
                        case 16:
                        case 17:
                        case 18:
                        case 19:
                        case 20:
                        case 21:
                            break;
                        }
                    if (message.ty != null && message.hasOwnProperty("ty")) {
                        let error = $root.baml_bridge.cffi.v1.BamlTy.verify(message.ty, long + 1);
                        if (error)
                            return "ty." + error;
                    }
                    if (message.pin != null && message.hasOwnProperty("pin"))
                        if (!$util.isInteger(message.pin) && !(message.pin && $util.isInteger(message.pin.low) && $util.isInteger(message.pin.high)))
                            return "pin: integer|Long expected";
                    return null;
                };

                BamlOutboundHandle.fromObject = function fromObject(object, long) {
                    if (object instanceof $root.baml_bridge.cffi.v1.BamlOutboundHandle)
                        return object;
                    if (!$util.isObject(object))
                        throw TypeError(".baml_bridge.cffi.v1.BamlOutboundHandle: object expected");
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let message = new $root.baml_bridge.cffi.v1.BamlOutboundHandle();
                    if (object.key != null)
                        if ($util.Long)
                            message.key = $util.Long.fromValue(object.key, true);
                        else if (typeof object.key === "string")
                            message.key = parseInt(object.key, 10);
                        else if (typeof object.key === "number")
                            message.key = object.key;
                        else if (typeof object.key === "object")
                            message.key = new $util.LongBits(object.key.low >>> 0, object.key.high >>> 0).toNumber(true);
                    switch (object.handleType) {
                    default:
                        if (typeof object.handleType === "number") {
                            message.handleType = object.handleType;
                            break;
                        }
                        break;
                    case "HANDLE_UNSPECIFIED":
                    case 0:
                        message.handleType = 0;
                        break;
                    case "UNTAGGED_BEX_HEAP":
                    case 2:
                        message.handleType = 2;
                        break;
                    case "FUNCTION_REF":
                    case 5:
                        message.handleType = 5;
                        break;
                    case "ADT_MEDIA_IMAGE":
                    case 6:
                        message.handleType = 6;
                        break;
                    case "ADT_MEDIA_AUDIO":
                    case 7:
                        message.handleType = 7;
                        break;
                    case "ADT_MEDIA_VIDEO":
                    case 8:
                        message.handleType = 8;
                        break;
                    case "ADT_MEDIA_PDF":
                    case 9:
                        message.handleType = 9;
                        break;
                    case "ADT_PROMPT_AST":
                    case 11:
                        message.handleType = 11;
                        break;
                    case "ADT_TAGGED_HEAP_HANDLE":
                    case 14:
                        message.handleType = 14;
                        break;
                    case "HOST_VALUE_CALLABLE":
                    case 15:
                        message.handleType = 15;
                        break;
                    case "HOST_VALUE_OPAQUE":
                    case 16:
                        message.handleType = 16;
                        break;
                    case "ADT_FUNCTION_SPEC":
                    case 17:
                        message.handleType = 17;
                        break;
                    case "ADT_RUNTIME_VALUE":
                    case 18:
                        message.handleType = 18;
                        break;
                    case "INVOCATION_STATE":
                    case 19:
                        message.handleType = 19;
                        break;
                    case "TRACE_RESERVATION":
                    case 20:
                        message.handleType = 20;
                        break;
                    case "HOST_VALUE_PIN":
                    case 21:
                        message.handleType = 21;
                        break;
                    }
                    if (object.ty != null) {
                        if (!$util.isObject(object.ty))
                            throw TypeError(".baml_bridge.cffi.v1.BamlOutboundHandle.ty: object expected");
                        message.ty = $root.baml_bridge.cffi.v1.BamlTy.fromObject(object.ty, long + 1);
                    }
                    if (object.pin != null)
                        if ($util.Long)
                            message.pin = $util.Long.fromValue(object.pin, true);
                        else if (typeof object.pin === "string")
                            message.pin = parseInt(object.pin, 10);
                        else if (typeof object.pin === "number")
                            message.pin = object.pin;
                        else if (typeof object.pin === "object")
                            message.pin = new $util.LongBits(object.pin.low >>> 0, object.pin.high >>> 0).toNumber(true);
                    return message;
                };

                BamlOutboundHandle.toObject = function toObject(message, options, q) {
                    if (!options)
                        options = {};
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    let object = {};
                    if (options.defaults) {
                        if ($util.Long) {
                            let long = new $util.Long(0, 0, true);
                            object.key = options.longs === String ? long.toString() : options.longs === Number ? long.toNumber() : typeof BigInt !== "undefined" && options.longs === BigInt ? long.toBigInt() : long;
                        } else
                            object.key = options.longs === String ? "0" : typeof BigInt !== "undefined" && options.longs === BigInt ? BigInt("0") : 0;
                        object.handleType = options.enums === String ? "HANDLE_UNSPECIFIED" : 0;
                        object.ty = null;
                        if ($util.Long) {
                            let long = new $util.Long(0, 0, true);
                            object.pin = options.longs === String ? long.toString() : options.longs === Number ? long.toNumber() : typeof BigInt !== "undefined" && options.longs === BigInt ? long.toBigInt() : long;
                        } else
                            object.pin = options.longs === String ? "0" : typeof BigInt !== "undefined" && options.longs === BigInt ? BigInt("0") : 0;
                    }
                    if (message.key != null && message.hasOwnProperty("key"))
                        if (typeof BigInt !== "undefined" && options.longs === BigInt)
                            object.key = typeof message.key === "number" ? BigInt(message.key) : $util.Long.fromBits(message.key.low >>> 0, message.key.high >>> 0, true).toBigInt();
                        else if (typeof message.key === "number")
                            object.key = options.longs === String ? String(message.key) : message.key;
                        else
                            object.key = options.longs === String ? $util.Long.prototype.toString.call(message.key) : options.longs === Number ? new $util.LongBits(message.key.low >>> 0, message.key.high >>> 0).toNumber(true) : message.key;
                    if (message.handleType != null && message.hasOwnProperty("handleType"))
                        object.handleType = options.enums === String ? $root.baml_bridge.cffi.v1.BamlHandleType[message.handleType] === undefined ? message.handleType : $root.baml_bridge.cffi.v1.BamlHandleType[message.handleType] : message.handleType;
                    if (message.ty != null && message.hasOwnProperty("ty"))
                        object.ty = $root.baml_bridge.cffi.v1.BamlTy.toObject(message.ty, options, q + 1);
                    if (message.pin != null && message.hasOwnProperty("pin"))
                        if (typeof BigInt !== "undefined" && options.longs === BigInt)
                            object.pin = typeof message.pin === "number" ? BigInt(message.pin) : $util.Long.fromBits(message.pin.low >>> 0, message.pin.high >>> 0, true).toBigInt();
                        else if (typeof message.pin === "number")
                            object.pin = options.longs === String ? String(message.pin) : message.pin;
                        else
                            object.pin = options.longs === String ? $util.Long.prototype.toString.call(message.pin) : options.longs === Number ? new $util.LongBits(message.pin.low >>> 0, message.pin.high >>> 0).toNumber(true) : message.pin;
                    return object;
                };

                BamlOutboundHandle.prototype.toJSON = function toJSON() {
                    return this.constructor.toObject(this, $protobuf.util.toJSONOptions);
                };

                BamlOutboundHandle.getTypeUrl = function getTypeUrl(typeUrlPrefix) {
                    if (typeUrlPrefix === undefined) {
                        typeUrlPrefix = "type.googleapis.com";
                    }
                    return typeUrlPrefix + "/baml_bridge.cffi.v1.BamlOutboundHandle";
                };

                return BamlOutboundHandle;
            })();

            v1.BamlValueNull = (function() {

                function BamlValueNull(properties) {
                    if (properties)
                        for (let keys = Object.keys(properties), i = 0; i < keys.length; ++i)
                            if (properties[keys[i]] != null && keys[i] !== "__proto__")
                                this[keys[i]] = properties[keys[i]];
                }

                BamlValueNull.create = function create(properties) {
                    return new BamlValueNull(properties);
                };

                BamlValueNull.encode = function encode(message, writer, q) {
                    if (!writer)
                        writer = $Writer.create();
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    return writer;
                };

                BamlValueNull.encodeDelimited = function encodeDelimited(message, writer) {
                    return this.encode(message, writer && writer.len ? writer.fork() : writer).ldelim();
                };

                BamlValueNull.decode = function decode(reader, length, error, long) {
                    if (!(reader instanceof $Reader))
                        reader = $Reader.create(reader);
                    if (long === undefined)
                        long = 0;
                    if (long > $Reader.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let end = length === undefined ? reader.len : reader.pos + length, message = new $root.baml_bridge.cffi.v1.BamlValueNull();
                    while (reader.pos < end) {
                        let tag = reader.uint32();
                        if (tag === error)
                            break;
                        switch (tag >>> 3) {
                        default:
                            reader.skipType(tag & 7, long);
                            break;
                        }
                    }
                    return message;
                };

                BamlValueNull.decodeDelimited = function decodeDelimited(reader) {
                    if (!(reader instanceof $Reader))
                        reader = new $Reader(reader);
                    return this.decode(reader, reader.uint32());
                };

                BamlValueNull.verify = function verify(message, long) {
                    if (typeof message !== "object" || message === null)
                        return "object expected";
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        return "maximum nesting depth exceeded";
                    return null;
                };

                BamlValueNull.fromObject = function fromObject(object, long) {
                    if (object instanceof $root.baml_bridge.cffi.v1.BamlValueNull)
                        return object;
                    if (!$util.isObject(object))
                        throw TypeError(".baml_bridge.cffi.v1.BamlValueNull: object expected");
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    return new $root.baml_bridge.cffi.v1.BamlValueNull();
                };

                BamlValueNull.toObject = function toObject() {
                    return {};
                };

                BamlValueNull.prototype.toJSON = function toJSON() {
                    return this.constructor.toObject(this, $protobuf.util.toJSONOptions);
                };

                BamlValueNull.getTypeUrl = function getTypeUrl(typeUrlPrefix) {
                    if (typeUrlPrefix === undefined) {
                        typeUrlPrefix = "type.googleapis.com";
                    }
                    return typeUrlPrefix + "/baml_bridge.cffi.v1.BamlValueNull";
                };

                return BamlValueNull;
            })();

            v1.BamlValueList = (function() {

                function BamlValueList(properties) {
                    this.items = [];
                    if (properties)
                        for (let keys = Object.keys(properties), i = 0; i < keys.length; ++i)
                            if (properties[keys[i]] != null && keys[i] !== "__proto__")
                                this[keys[i]] = properties[keys[i]];
                }

                BamlValueList.prototype.itemType = null;

                BamlValueList.prototype.items = $util.emptyArray;

                BamlValueList.create = function create(properties) {
                    return new BamlValueList(properties);
                };

                BamlValueList.encode = function encode(message, writer, q) {
                    if (!writer)
                        writer = $Writer.create();
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    if (message.itemType != null && Object.hasOwnProperty.call(message, "itemType"))
                        $root.baml_bridge.cffi.v1.BamlTy.encode(message.itemType, writer.uint32(10).fork(), q + 1).ldelim();
                    if (message.items != null && message.items.length)
                        for (let i = 0; i < message.items.length; ++i)
                            $root.baml_bridge.cffi.v1.BamlOutboundValue.encode(message.items[i], writer.uint32(18).fork(), q + 1).ldelim();
                    return writer;
                };

                BamlValueList.encodeDelimited = function encodeDelimited(message, writer) {
                    return this.encode(message, writer && writer.len ? writer.fork() : writer).ldelim();
                };

                BamlValueList.decode = function decode(reader, length, error, long) {
                    if (!(reader instanceof $Reader))
                        reader = $Reader.create(reader);
                    if (long === undefined)
                        long = 0;
                    if (long > $Reader.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let end = length === undefined ? reader.len : reader.pos + length, message = new $root.baml_bridge.cffi.v1.BamlValueList();
                    while (reader.pos < end) {
                        let tag = reader.uint32();
                        if (tag === error)
                            break;
                        switch (tag >>> 3) {
                        case 1: {
                                message.itemType = $root.baml_bridge.cffi.v1.BamlTy.decode(reader, reader.uint32(), undefined, long + 1);
                                break;
                            }
                        case 2: {
                                if (!(message.items && message.items.length))
                                    message.items = [];
                                message.items.push($root.baml_bridge.cffi.v1.BamlOutboundValue.decode(reader, reader.uint32(), undefined, long + 1));
                                break;
                            }
                        default:
                            reader.skipType(tag & 7, long);
                            break;
                        }
                    }
                    return message;
                };

                BamlValueList.decodeDelimited = function decodeDelimited(reader) {
                    if (!(reader instanceof $Reader))
                        reader = new $Reader(reader);
                    return this.decode(reader, reader.uint32());
                };

                BamlValueList.verify = function verify(message, long) {
                    if (typeof message !== "object" || message === null)
                        return "object expected";
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        return "maximum nesting depth exceeded";
                    if (message.itemType != null && message.hasOwnProperty("itemType")) {
                        let error = $root.baml_bridge.cffi.v1.BamlTy.verify(message.itemType, long + 1);
                        if (error)
                            return "itemType." + error;
                    }
                    if (message.items != null && message.hasOwnProperty("items")) {
                        if (!Array.isArray(message.items))
                            return "items: array expected";
                        for (let i = 0; i < message.items.length; ++i) {
                            let error = $root.baml_bridge.cffi.v1.BamlOutboundValue.verify(message.items[i], long + 1);
                            if (error)
                                return "items." + error;
                        }
                    }
                    return null;
                };

                BamlValueList.fromObject = function fromObject(object, long) {
                    if (object instanceof $root.baml_bridge.cffi.v1.BamlValueList)
                        return object;
                    if (!$util.isObject(object))
                        throw TypeError(".baml_bridge.cffi.v1.BamlValueList: object expected");
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let message = new $root.baml_bridge.cffi.v1.BamlValueList();
                    if (object.itemType != null) {
                        if (!$util.isObject(object.itemType))
                            throw TypeError(".baml_bridge.cffi.v1.BamlValueList.itemType: object expected");
                        message.itemType = $root.baml_bridge.cffi.v1.BamlTy.fromObject(object.itemType, long + 1);
                    }
                    if (object.items) {
                        if (!Array.isArray(object.items))
                            throw TypeError(".baml_bridge.cffi.v1.BamlValueList.items: array expected");
                        message.items = [];
                        for (let i = 0; i < object.items.length; ++i) {
                            if (!$util.isObject(object.items[i]))
                                throw TypeError(".baml_bridge.cffi.v1.BamlValueList.items: object expected");
                            message.items[i] = $root.baml_bridge.cffi.v1.BamlOutboundValue.fromObject(object.items[i], long + 1);
                        }
                    }
                    return message;
                };

                BamlValueList.toObject = function toObject(message, options, q) {
                    if (!options)
                        options = {};
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    let object = {};
                    if (options.arrays || options.defaults)
                        object.items = [];
                    if (options.defaults)
                        object.itemType = null;
                    if (message.itemType != null && message.hasOwnProperty("itemType"))
                        object.itemType = $root.baml_bridge.cffi.v1.BamlTy.toObject(message.itemType, options, q + 1);
                    if (message.items && message.items.length) {
                        object.items = [];
                        for (let j = 0; j < message.items.length; ++j)
                            object.items[j] = $root.baml_bridge.cffi.v1.BamlOutboundValue.toObject(message.items[j], options, q + 1);
                    }
                    return object;
                };

                BamlValueList.prototype.toJSON = function toJSON() {
                    return this.constructor.toObject(this, $protobuf.util.toJSONOptions);
                };

                BamlValueList.getTypeUrl = function getTypeUrl(typeUrlPrefix) {
                    if (typeUrlPrefix === undefined) {
                        typeUrlPrefix = "type.googleapis.com";
                    }
                    return typeUrlPrefix + "/baml_bridge.cffi.v1.BamlValueList";
                };

                return BamlValueList;
            })();

            v1.BamlValueTuple = (function() {

                function BamlValueTuple(properties) {
                    this.items = [];
                    if (properties)
                        for (let keys = Object.keys(properties), i = 0; i < keys.length; ++i)
                            if (properties[keys[i]] != null && keys[i] !== "__proto__")
                                this[keys[i]] = properties[keys[i]];
                }

                BamlValueTuple.prototype.items = $util.emptyArray;

                BamlValueTuple.prototype.tupleType = null;

                BamlValueTuple.create = function create(properties) {
                    return new BamlValueTuple(properties);
                };

                BamlValueTuple.encode = function encode(message, writer, q) {
                    if (!writer)
                        writer = $Writer.create();
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    if (message.items != null && message.items.length)
                        for (let i = 0; i < message.items.length; ++i)
                            $root.baml_bridge.cffi.v1.BamlOutboundValue.encode(message.items[i], writer.uint32(10).fork(), q + 1).ldelim();
                    if (message.tupleType != null && Object.hasOwnProperty.call(message, "tupleType"))
                        $root.baml_bridge.cffi.v1.BamlTy.encode(message.tupleType, writer.uint32(18).fork(), q + 1).ldelim();
                    return writer;
                };

                BamlValueTuple.encodeDelimited = function encodeDelimited(message, writer) {
                    return this.encode(message, writer && writer.len ? writer.fork() : writer).ldelim();
                };

                BamlValueTuple.decode = function decode(reader, length, error, long) {
                    if (!(reader instanceof $Reader))
                        reader = $Reader.create(reader);
                    if (long === undefined)
                        long = 0;
                    if (long > $Reader.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let end = length === undefined ? reader.len : reader.pos + length, message = new $root.baml_bridge.cffi.v1.BamlValueTuple();
                    while (reader.pos < end) {
                        let tag = reader.uint32();
                        if (tag === error)
                            break;
                        switch (tag >>> 3) {
                        case 1: {
                                if (!(message.items && message.items.length))
                                    message.items = [];
                                message.items.push($root.baml_bridge.cffi.v1.BamlOutboundValue.decode(reader, reader.uint32(), undefined, long + 1));
                                break;
                            }
                        case 2: {
                                message.tupleType = $root.baml_bridge.cffi.v1.BamlTy.decode(reader, reader.uint32(), undefined, long + 1);
                                break;
                            }
                        default:
                            reader.skipType(tag & 7, long);
                            break;
                        }
                    }
                    return message;
                };

                BamlValueTuple.decodeDelimited = function decodeDelimited(reader) {
                    if (!(reader instanceof $Reader))
                        reader = new $Reader(reader);
                    return this.decode(reader, reader.uint32());
                };

                BamlValueTuple.verify = function verify(message, long) {
                    if (typeof message !== "object" || message === null)
                        return "object expected";
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        return "maximum nesting depth exceeded";
                    if (message.items != null && message.hasOwnProperty("items")) {
                        if (!Array.isArray(message.items))
                            return "items: array expected";
                        for (let i = 0; i < message.items.length; ++i) {
                            let error = $root.baml_bridge.cffi.v1.BamlOutboundValue.verify(message.items[i], long + 1);
                            if (error)
                                return "items." + error;
                        }
                    }
                    if (message.tupleType != null && message.hasOwnProperty("tupleType")) {
                        let error = $root.baml_bridge.cffi.v1.BamlTy.verify(message.tupleType, long + 1);
                        if (error)
                            return "tupleType." + error;
                    }
                    return null;
                };

                BamlValueTuple.fromObject = function fromObject(object, long) {
                    if (object instanceof $root.baml_bridge.cffi.v1.BamlValueTuple)
                        return object;
                    if (!$util.isObject(object))
                        throw TypeError(".baml_bridge.cffi.v1.BamlValueTuple: object expected");
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let message = new $root.baml_bridge.cffi.v1.BamlValueTuple();
                    if (object.items) {
                        if (!Array.isArray(object.items))
                            throw TypeError(".baml_bridge.cffi.v1.BamlValueTuple.items: array expected");
                        message.items = [];
                        for (let i = 0; i < object.items.length; ++i) {
                            if (!$util.isObject(object.items[i]))
                                throw TypeError(".baml_bridge.cffi.v1.BamlValueTuple.items: object expected");
                            message.items[i] = $root.baml_bridge.cffi.v1.BamlOutboundValue.fromObject(object.items[i], long + 1);
                        }
                    }
                    if (object.tupleType != null) {
                        if (!$util.isObject(object.tupleType))
                            throw TypeError(".baml_bridge.cffi.v1.BamlValueTuple.tupleType: object expected");
                        message.tupleType = $root.baml_bridge.cffi.v1.BamlTy.fromObject(object.tupleType, long + 1);
                    }
                    return message;
                };

                BamlValueTuple.toObject = function toObject(message, options, q) {
                    if (!options)
                        options = {};
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    let object = {};
                    if (options.arrays || options.defaults)
                        object.items = [];
                    if (options.defaults)
                        object.tupleType = null;
                    if (message.items && message.items.length) {
                        object.items = [];
                        for (let j = 0; j < message.items.length; ++j)
                            object.items[j] = $root.baml_bridge.cffi.v1.BamlOutboundValue.toObject(message.items[j], options, q + 1);
                    }
                    if (message.tupleType != null && message.hasOwnProperty("tupleType"))
                        object.tupleType = $root.baml_bridge.cffi.v1.BamlTy.toObject(message.tupleType, options, q + 1);
                    return object;
                };

                BamlValueTuple.prototype.toJSON = function toJSON() {
                    return this.constructor.toObject(this, $protobuf.util.toJSONOptions);
                };

                BamlValueTuple.getTypeUrl = function getTypeUrl(typeUrlPrefix) {
                    if (typeUrlPrefix === undefined) {
                        typeUrlPrefix = "type.googleapis.com";
                    }
                    return typeUrlPrefix + "/baml_bridge.cffi.v1.BamlValueTuple";
                };

                return BamlValueTuple;
            })();

            v1.BamlOutboundMapEntry = (function() {

                function BamlOutboundMapEntry(properties) {
                    if (properties)
                        for (let keys = Object.keys(properties), i = 0; i < keys.length; ++i)
                            if (properties[keys[i]] != null && keys[i] !== "__proto__")
                                this[keys[i]] = properties[keys[i]];
                }

                BamlOutboundMapEntry.prototype.key = "";

                BamlOutboundMapEntry.prototype.value = null;

                BamlOutboundMapEntry.create = function create(properties) {
                    return new BamlOutboundMapEntry(properties);
                };

                BamlOutboundMapEntry.encode = function encode(message, writer, q) {
                    if (!writer)
                        writer = $Writer.create();
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    if (message.key != null && Object.hasOwnProperty.call(message, "key"))
                        writer.uint32(10).string(message.key);
                    if (message.value != null && Object.hasOwnProperty.call(message, "value"))
                        $root.baml_bridge.cffi.v1.BamlOutboundValue.encode(message.value, writer.uint32(18).fork(), q + 1).ldelim();
                    return writer;
                };

                BamlOutboundMapEntry.encodeDelimited = function encodeDelimited(message, writer) {
                    return this.encode(message, writer && writer.len ? writer.fork() : writer).ldelim();
                };

                BamlOutboundMapEntry.decode = function decode(reader, length, error, long) {
                    if (!(reader instanceof $Reader))
                        reader = $Reader.create(reader);
                    if (long === undefined)
                        long = 0;
                    if (long > $Reader.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let end = length === undefined ? reader.len : reader.pos + length, message = new $root.baml_bridge.cffi.v1.BamlOutboundMapEntry();
                    while (reader.pos < end) {
                        let tag = reader.uint32();
                        if (tag === error)
                            break;
                        switch (tag >>> 3) {
                        case 1: {
                                message.key = reader.string();
                                break;
                            }
                        case 2: {
                                message.value = $root.baml_bridge.cffi.v1.BamlOutboundValue.decode(reader, reader.uint32(), undefined, long + 1);
                                break;
                            }
                        default:
                            reader.skipType(tag & 7, long);
                            break;
                        }
                    }
                    return message;
                };

                BamlOutboundMapEntry.decodeDelimited = function decodeDelimited(reader) {
                    if (!(reader instanceof $Reader))
                        reader = new $Reader(reader);
                    return this.decode(reader, reader.uint32());
                };

                BamlOutboundMapEntry.verify = function verify(message, long) {
                    if (typeof message !== "object" || message === null)
                        return "object expected";
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        return "maximum nesting depth exceeded";
                    if (message.key != null && message.hasOwnProperty("key"))
                        if (!$util.isString(message.key))
                            return "key: string expected";
                    if (message.value != null && message.hasOwnProperty("value")) {
                        let error = $root.baml_bridge.cffi.v1.BamlOutboundValue.verify(message.value, long + 1);
                        if (error)
                            return "value." + error;
                    }
                    return null;
                };

                BamlOutboundMapEntry.fromObject = function fromObject(object, long) {
                    if (object instanceof $root.baml_bridge.cffi.v1.BamlOutboundMapEntry)
                        return object;
                    if (!$util.isObject(object))
                        throw TypeError(".baml_bridge.cffi.v1.BamlOutboundMapEntry: object expected");
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let message = new $root.baml_bridge.cffi.v1.BamlOutboundMapEntry();
                    if (object.key != null)
                        message.key = String(object.key);
                    if (object.value != null) {
                        if (!$util.isObject(object.value))
                            throw TypeError(".baml_bridge.cffi.v1.BamlOutboundMapEntry.value: object expected");
                        message.value = $root.baml_bridge.cffi.v1.BamlOutboundValue.fromObject(object.value, long + 1);
                    }
                    return message;
                };

                BamlOutboundMapEntry.toObject = function toObject(message, options, q) {
                    if (!options)
                        options = {};
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    let object = {};
                    if (options.defaults) {
                        object.key = "";
                        object.value = null;
                    }
                    if (message.key != null && message.hasOwnProperty("key"))
                        object.key = message.key;
                    if (message.value != null && message.hasOwnProperty("value"))
                        object.value = $root.baml_bridge.cffi.v1.BamlOutboundValue.toObject(message.value, options, q + 1);
                    return object;
                };

                BamlOutboundMapEntry.prototype.toJSON = function toJSON() {
                    return this.constructor.toObject(this, $protobuf.util.toJSONOptions);
                };

                BamlOutboundMapEntry.getTypeUrl = function getTypeUrl(typeUrlPrefix) {
                    if (typeUrlPrefix === undefined) {
                        typeUrlPrefix = "type.googleapis.com";
                    }
                    return typeUrlPrefix + "/baml_bridge.cffi.v1.BamlOutboundMapEntry";
                };

                return BamlOutboundMapEntry;
            })();

            v1.BamlValueMap = (function() {

                function BamlValueMap(properties) {
                    this.entries = [];
                    if (properties)
                        for (let keys = Object.keys(properties), i = 0; i < keys.length; ++i)
                            if (properties[keys[i]] != null && keys[i] !== "__proto__")
                                this[keys[i]] = properties[keys[i]];
                }

                BamlValueMap.prototype.keyType = null;

                BamlValueMap.prototype.valueType = null;

                BamlValueMap.prototype.entries = $util.emptyArray;

                BamlValueMap.create = function create(properties) {
                    return new BamlValueMap(properties);
                };

                BamlValueMap.encode = function encode(message, writer, q) {
                    if (!writer)
                        writer = $Writer.create();
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    if (message.keyType != null && Object.hasOwnProperty.call(message, "keyType"))
                        $root.baml_bridge.cffi.v1.BamlTy.encode(message.keyType, writer.uint32(10).fork(), q + 1).ldelim();
                    if (message.valueType != null && Object.hasOwnProperty.call(message, "valueType"))
                        $root.baml_bridge.cffi.v1.BamlTy.encode(message.valueType, writer.uint32(18).fork(), q + 1).ldelim();
                    if (message.entries != null && message.entries.length)
                        for (let i = 0; i < message.entries.length; ++i)
                            $root.baml_bridge.cffi.v1.BamlOutboundMapEntry.encode(message.entries[i], writer.uint32(26).fork(), q + 1).ldelim();
                    return writer;
                };

                BamlValueMap.encodeDelimited = function encodeDelimited(message, writer) {
                    return this.encode(message, writer && writer.len ? writer.fork() : writer).ldelim();
                };

                BamlValueMap.decode = function decode(reader, length, error, long) {
                    if (!(reader instanceof $Reader))
                        reader = $Reader.create(reader);
                    if (long === undefined)
                        long = 0;
                    if (long > $Reader.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let end = length === undefined ? reader.len : reader.pos + length, message = new $root.baml_bridge.cffi.v1.BamlValueMap();
                    while (reader.pos < end) {
                        let tag = reader.uint32();
                        if (tag === error)
                            break;
                        switch (tag >>> 3) {
                        case 1: {
                                message.keyType = $root.baml_bridge.cffi.v1.BamlTy.decode(reader, reader.uint32(), undefined, long + 1);
                                break;
                            }
                        case 2: {
                                message.valueType = $root.baml_bridge.cffi.v1.BamlTy.decode(reader, reader.uint32(), undefined, long + 1);
                                break;
                            }
                        case 3: {
                                if (!(message.entries && message.entries.length))
                                    message.entries = [];
                                message.entries.push($root.baml_bridge.cffi.v1.BamlOutboundMapEntry.decode(reader, reader.uint32(), undefined, long + 1));
                                break;
                            }
                        default:
                            reader.skipType(tag & 7, long);
                            break;
                        }
                    }
                    return message;
                };

                BamlValueMap.decodeDelimited = function decodeDelimited(reader) {
                    if (!(reader instanceof $Reader))
                        reader = new $Reader(reader);
                    return this.decode(reader, reader.uint32());
                };

                BamlValueMap.verify = function verify(message, long) {
                    if (typeof message !== "object" || message === null)
                        return "object expected";
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        return "maximum nesting depth exceeded";
                    if (message.keyType != null && message.hasOwnProperty("keyType")) {
                        let error = $root.baml_bridge.cffi.v1.BamlTy.verify(message.keyType, long + 1);
                        if (error)
                            return "keyType." + error;
                    }
                    if (message.valueType != null && message.hasOwnProperty("valueType")) {
                        let error = $root.baml_bridge.cffi.v1.BamlTy.verify(message.valueType, long + 1);
                        if (error)
                            return "valueType." + error;
                    }
                    if (message.entries != null && message.hasOwnProperty("entries")) {
                        if (!Array.isArray(message.entries))
                            return "entries: array expected";
                        for (let i = 0; i < message.entries.length; ++i) {
                            let error = $root.baml_bridge.cffi.v1.BamlOutboundMapEntry.verify(message.entries[i], long + 1);
                            if (error)
                                return "entries." + error;
                        }
                    }
                    return null;
                };

                BamlValueMap.fromObject = function fromObject(object, long) {
                    if (object instanceof $root.baml_bridge.cffi.v1.BamlValueMap)
                        return object;
                    if (!$util.isObject(object))
                        throw TypeError(".baml_bridge.cffi.v1.BamlValueMap: object expected");
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let message = new $root.baml_bridge.cffi.v1.BamlValueMap();
                    if (object.keyType != null) {
                        if (!$util.isObject(object.keyType))
                            throw TypeError(".baml_bridge.cffi.v1.BamlValueMap.keyType: object expected");
                        message.keyType = $root.baml_bridge.cffi.v1.BamlTy.fromObject(object.keyType, long + 1);
                    }
                    if (object.valueType != null) {
                        if (!$util.isObject(object.valueType))
                            throw TypeError(".baml_bridge.cffi.v1.BamlValueMap.valueType: object expected");
                        message.valueType = $root.baml_bridge.cffi.v1.BamlTy.fromObject(object.valueType, long + 1);
                    }
                    if (object.entries) {
                        if (!Array.isArray(object.entries))
                            throw TypeError(".baml_bridge.cffi.v1.BamlValueMap.entries: array expected");
                        message.entries = [];
                        for (let i = 0; i < object.entries.length; ++i) {
                            if (!$util.isObject(object.entries[i]))
                                throw TypeError(".baml_bridge.cffi.v1.BamlValueMap.entries: object expected");
                            message.entries[i] = $root.baml_bridge.cffi.v1.BamlOutboundMapEntry.fromObject(object.entries[i], long + 1);
                        }
                    }
                    return message;
                };

                BamlValueMap.toObject = function toObject(message, options, q) {
                    if (!options)
                        options = {};
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    let object = {};
                    if (options.arrays || options.defaults)
                        object.entries = [];
                    if (options.defaults) {
                        object.keyType = null;
                        object.valueType = null;
                    }
                    if (message.keyType != null && message.hasOwnProperty("keyType"))
                        object.keyType = $root.baml_bridge.cffi.v1.BamlTy.toObject(message.keyType, options, q + 1);
                    if (message.valueType != null && message.hasOwnProperty("valueType"))
                        object.valueType = $root.baml_bridge.cffi.v1.BamlTy.toObject(message.valueType, options, q + 1);
                    if (message.entries && message.entries.length) {
                        object.entries = [];
                        for (let j = 0; j < message.entries.length; ++j)
                            object.entries[j] = $root.baml_bridge.cffi.v1.BamlOutboundMapEntry.toObject(message.entries[j], options, q + 1);
                    }
                    return object;
                };

                BamlValueMap.prototype.toJSON = function toJSON() {
                    return this.constructor.toObject(this, $protobuf.util.toJSONOptions);
                };

                BamlValueMap.getTypeUrl = function getTypeUrl(typeUrlPrefix) {
                    if (typeUrlPrefix === undefined) {
                        typeUrlPrefix = "type.googleapis.com";
                    }
                    return typeUrlPrefix + "/baml_bridge.cffi.v1.BamlValueMap";
                };

                return BamlValueMap;
            })();

            v1.BamlValueClass = (function() {

                function BamlValueClass(properties) {
                    this.fields = [];
                    this.typeArgs = [];
                    if (properties)
                        for (let keys = Object.keys(properties), i = 0; i < keys.length; ++i)
                            if (properties[keys[i]] != null && keys[i] !== "__proto__")
                                this[keys[i]] = properties[keys[i]];
                }

                BamlValueClass.prototype.name = "";

                BamlValueClass.prototype.fields = $util.emptyArray;

                BamlValueClass.prototype.typeArgs = $util.emptyArray;

                BamlValueClass.create = function create(properties) {
                    return new BamlValueClass(properties);
                };

                BamlValueClass.encode = function encode(message, writer, q) {
                    if (!writer)
                        writer = $Writer.create();
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    if (message.name != null && Object.hasOwnProperty.call(message, "name"))
                        writer.uint32(10).string(message.name);
                    if (message.fields != null && message.fields.length)
                        for (let i = 0; i < message.fields.length; ++i)
                            $root.baml_bridge.cffi.v1.BamlOutboundMapEntry.encode(message.fields[i], writer.uint32(18).fork(), q + 1).ldelim();
                    if (message.typeArgs != null && message.typeArgs.length)
                        for (let i = 0; i < message.typeArgs.length; ++i)
                            $root.baml_bridge.cffi.v1.BamlTy.encode(message.typeArgs[i], writer.uint32(26).fork(), q + 1).ldelim();
                    return writer;
                };

                BamlValueClass.encodeDelimited = function encodeDelimited(message, writer) {
                    return this.encode(message, writer && writer.len ? writer.fork() : writer).ldelim();
                };

                BamlValueClass.decode = function decode(reader, length, error, long) {
                    if (!(reader instanceof $Reader))
                        reader = $Reader.create(reader);
                    if (long === undefined)
                        long = 0;
                    if (long > $Reader.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let end = length === undefined ? reader.len : reader.pos + length, message = new $root.baml_bridge.cffi.v1.BamlValueClass();
                    while (reader.pos < end) {
                        let tag = reader.uint32();
                        if (tag === error)
                            break;
                        switch (tag >>> 3) {
                        case 1: {
                                message.name = reader.string();
                                break;
                            }
                        case 2: {
                                if (!(message.fields && message.fields.length))
                                    message.fields = [];
                                message.fields.push($root.baml_bridge.cffi.v1.BamlOutboundMapEntry.decode(reader, reader.uint32(), undefined, long + 1));
                                break;
                            }
                        case 3: {
                                if (!(message.typeArgs && message.typeArgs.length))
                                    message.typeArgs = [];
                                message.typeArgs.push($root.baml_bridge.cffi.v1.BamlTy.decode(reader, reader.uint32(), undefined, long + 1));
                                break;
                            }
                        default:
                            reader.skipType(tag & 7, long);
                            break;
                        }
                    }
                    return message;
                };

                BamlValueClass.decodeDelimited = function decodeDelimited(reader) {
                    if (!(reader instanceof $Reader))
                        reader = new $Reader(reader);
                    return this.decode(reader, reader.uint32());
                };

                BamlValueClass.verify = function verify(message, long) {
                    if (typeof message !== "object" || message === null)
                        return "object expected";
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        return "maximum nesting depth exceeded";
                    if (message.name != null && message.hasOwnProperty("name"))
                        if (!$util.isString(message.name))
                            return "name: string expected";
                    if (message.fields != null && message.hasOwnProperty("fields")) {
                        if (!Array.isArray(message.fields))
                            return "fields: array expected";
                        for (let i = 0; i < message.fields.length; ++i) {
                            let error = $root.baml_bridge.cffi.v1.BamlOutboundMapEntry.verify(message.fields[i], long + 1);
                            if (error)
                                return "fields." + error;
                        }
                    }
                    if (message.typeArgs != null && message.hasOwnProperty("typeArgs")) {
                        if (!Array.isArray(message.typeArgs))
                            return "typeArgs: array expected";
                        for (let i = 0; i < message.typeArgs.length; ++i) {
                            let error = $root.baml_bridge.cffi.v1.BamlTy.verify(message.typeArgs[i], long + 1);
                            if (error)
                                return "typeArgs." + error;
                        }
                    }
                    return null;
                };

                BamlValueClass.fromObject = function fromObject(object, long) {
                    if (object instanceof $root.baml_bridge.cffi.v1.BamlValueClass)
                        return object;
                    if (!$util.isObject(object))
                        throw TypeError(".baml_bridge.cffi.v1.BamlValueClass: object expected");
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let message = new $root.baml_bridge.cffi.v1.BamlValueClass();
                    if (object.name != null)
                        message.name = String(object.name);
                    if (object.fields) {
                        if (!Array.isArray(object.fields))
                            throw TypeError(".baml_bridge.cffi.v1.BamlValueClass.fields: array expected");
                        message.fields = [];
                        for (let i = 0; i < object.fields.length; ++i) {
                            if (!$util.isObject(object.fields[i]))
                                throw TypeError(".baml_bridge.cffi.v1.BamlValueClass.fields: object expected");
                            message.fields[i] = $root.baml_bridge.cffi.v1.BamlOutboundMapEntry.fromObject(object.fields[i], long + 1);
                        }
                    }
                    if (object.typeArgs) {
                        if (!Array.isArray(object.typeArgs))
                            throw TypeError(".baml_bridge.cffi.v1.BamlValueClass.typeArgs: array expected");
                        message.typeArgs = [];
                        for (let i = 0; i < object.typeArgs.length; ++i) {
                            if (!$util.isObject(object.typeArgs[i]))
                                throw TypeError(".baml_bridge.cffi.v1.BamlValueClass.typeArgs: object expected");
                            message.typeArgs[i] = $root.baml_bridge.cffi.v1.BamlTy.fromObject(object.typeArgs[i], long + 1);
                        }
                    }
                    return message;
                };

                BamlValueClass.toObject = function toObject(message, options, q) {
                    if (!options)
                        options = {};
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    let object = {};
                    if (options.arrays || options.defaults) {
                        object.fields = [];
                        object.typeArgs = [];
                    }
                    if (options.defaults)
                        object.name = "";
                    if (message.name != null && message.hasOwnProperty("name"))
                        object.name = message.name;
                    if (message.fields && message.fields.length) {
                        object.fields = [];
                        for (let j = 0; j < message.fields.length; ++j)
                            object.fields[j] = $root.baml_bridge.cffi.v1.BamlOutboundMapEntry.toObject(message.fields[j], options, q + 1);
                    }
                    if (message.typeArgs && message.typeArgs.length) {
                        object.typeArgs = [];
                        for (let j = 0; j < message.typeArgs.length; ++j)
                            object.typeArgs[j] = $root.baml_bridge.cffi.v1.BamlTy.toObject(message.typeArgs[j], options, q + 1);
                    }
                    return object;
                };

                BamlValueClass.prototype.toJSON = function toJSON() {
                    return this.constructor.toObject(this, $protobuf.util.toJSONOptions);
                };

                BamlValueClass.getTypeUrl = function getTypeUrl(typeUrlPrefix) {
                    if (typeUrlPrefix === undefined) {
                        typeUrlPrefix = "type.googleapis.com";
                    }
                    return typeUrlPrefix + "/baml_bridge.cffi.v1.BamlValueClass";
                };

                return BamlValueClass;
            })();

            v1.BamlValueEnum = (function() {

                function BamlValueEnum(properties) {
                    if (properties)
                        for (let keys = Object.keys(properties), i = 0; i < keys.length; ++i)
                            if (properties[keys[i]] != null && keys[i] !== "__proto__")
                                this[keys[i]] = properties[keys[i]];
                }

                BamlValueEnum.prototype.name = "";

                BamlValueEnum.prototype.value = "";

                BamlValueEnum.prototype.isDynamic = false;

                BamlValueEnum.create = function create(properties) {
                    return new BamlValueEnum(properties);
                };

                BamlValueEnum.encode = function encode(message, writer, q) {
                    if (!writer)
                        writer = $Writer.create();
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    if (message.name != null && Object.hasOwnProperty.call(message, "name"))
                        writer.uint32(10).string(message.name);
                    if (message.value != null && Object.hasOwnProperty.call(message, "value"))
                        writer.uint32(18).string(message.value);
                    if (message.isDynamic != null && Object.hasOwnProperty.call(message, "isDynamic"))
                        writer.uint32(24).bool(message.isDynamic);
                    return writer;
                };

                BamlValueEnum.encodeDelimited = function encodeDelimited(message, writer) {
                    return this.encode(message, writer && writer.len ? writer.fork() : writer).ldelim();
                };

                BamlValueEnum.decode = function decode(reader, length, error, long) {
                    if (!(reader instanceof $Reader))
                        reader = $Reader.create(reader);
                    if (long === undefined)
                        long = 0;
                    if (long > $Reader.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let end = length === undefined ? reader.len : reader.pos + length, message = new $root.baml_bridge.cffi.v1.BamlValueEnum();
                    while (reader.pos < end) {
                        let tag = reader.uint32();
                        if (tag === error)
                            break;
                        switch (tag >>> 3) {
                        case 1: {
                                message.name = reader.string();
                                break;
                            }
                        case 2: {
                                message.value = reader.string();
                                break;
                            }
                        case 3: {
                                message.isDynamic = reader.bool();
                                break;
                            }
                        default:
                            reader.skipType(tag & 7, long);
                            break;
                        }
                    }
                    return message;
                };

                BamlValueEnum.decodeDelimited = function decodeDelimited(reader) {
                    if (!(reader instanceof $Reader))
                        reader = new $Reader(reader);
                    return this.decode(reader, reader.uint32());
                };

                BamlValueEnum.verify = function verify(message, long) {
                    if (typeof message !== "object" || message === null)
                        return "object expected";
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        return "maximum nesting depth exceeded";
                    if (message.name != null && message.hasOwnProperty("name"))
                        if (!$util.isString(message.name))
                            return "name: string expected";
                    if (message.value != null && message.hasOwnProperty("value"))
                        if (!$util.isString(message.value))
                            return "value: string expected";
                    if (message.isDynamic != null && message.hasOwnProperty("isDynamic"))
                        if (typeof message.isDynamic !== "boolean")
                            return "isDynamic: boolean expected";
                    return null;
                };

                BamlValueEnum.fromObject = function fromObject(object, long) {
                    if (object instanceof $root.baml_bridge.cffi.v1.BamlValueEnum)
                        return object;
                    if (!$util.isObject(object))
                        throw TypeError(".baml_bridge.cffi.v1.BamlValueEnum: object expected");
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let message = new $root.baml_bridge.cffi.v1.BamlValueEnum();
                    if (object.name != null)
                        message.name = String(object.name);
                    if (object.value != null)
                        message.value = String(object.value);
                    if (object.isDynamic != null)
                        message.isDynamic = Boolean(object.isDynamic);
                    return message;
                };

                BamlValueEnum.toObject = function toObject(message, options, q) {
                    if (!options)
                        options = {};
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    let object = {};
                    if (options.defaults) {
                        object.name = "";
                        object.value = "";
                        object.isDynamic = false;
                    }
                    if (message.name != null && message.hasOwnProperty("name"))
                        object.name = message.name;
                    if (message.value != null && message.hasOwnProperty("value"))
                        object.value = message.value;
                    if (message.isDynamic != null && message.hasOwnProperty("isDynamic"))
                        object.isDynamic = message.isDynamic;
                    return object;
                };

                BamlValueEnum.prototype.toJSON = function toJSON() {
                    return this.constructor.toObject(this, $protobuf.util.toJSONOptions);
                };

                BamlValueEnum.getTypeUrl = function getTypeUrl(typeUrlPrefix) {
                    if (typeUrlPrefix === undefined) {
                        typeUrlPrefix = "type.googleapis.com";
                    }
                    return typeUrlPrefix + "/baml_bridge.cffi.v1.BamlValueEnum";
                };

                return BamlValueEnum;
            })();

            v1.BamlValueUnionVariant = (function() {

                function BamlValueUnionVariant(properties) {
                    if (properties)
                        for (let keys = Object.keys(properties), i = 0; i < keys.length; ++i)
                            if (properties[keys[i]] != null && keys[i] !== "__proto__")
                                this[keys[i]] = properties[keys[i]];
                }

                BamlValueUnionVariant.prototype.name = "";

                BamlValueUnionVariant.prototype.isOptional = false;

                BamlValueUnionVariant.prototype.isSinglePattern = false;

                BamlValueUnionVariant.prototype.selfType = null;

                BamlValueUnionVariant.prototype.valueOptionName = "";

                BamlValueUnionVariant.prototype.value = null;

                BamlValueUnionVariant.prototype.selectedOptionIndex = null;

                let $oneOfFields;

                Object.defineProperty(BamlValueUnionVariant.prototype, "_selectedOptionIndex", {
                    get: $util.oneOfGetter($oneOfFields = ["selectedOptionIndex"]),
                    set: $util.oneOfSetter($oneOfFields)
                });

                BamlValueUnionVariant.create = function create(properties) {
                    return new BamlValueUnionVariant(properties);
                };

                BamlValueUnionVariant.encode = function encode(message, writer, q) {
                    if (!writer)
                        writer = $Writer.create();
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    if (message.name != null && Object.hasOwnProperty.call(message, "name"))
                        writer.uint32(10).string(message.name);
                    if (message.isOptional != null && Object.hasOwnProperty.call(message, "isOptional"))
                        writer.uint32(16).bool(message.isOptional);
                    if (message.isSinglePattern != null && Object.hasOwnProperty.call(message, "isSinglePattern"))
                        writer.uint32(24).bool(message.isSinglePattern);
                    if (message.selfType != null && Object.hasOwnProperty.call(message, "selfType"))
                        $root.baml_bridge.cffi.v1.BamlTy.encode(message.selfType, writer.uint32(34).fork(), q + 1).ldelim();
                    if (message.valueOptionName != null && Object.hasOwnProperty.call(message, "valueOptionName"))
                        writer.uint32(42).string(message.valueOptionName);
                    if (message.value != null && Object.hasOwnProperty.call(message, "value"))
                        $root.baml_bridge.cffi.v1.BamlOutboundValue.encode(message.value, writer.uint32(50).fork(), q + 1).ldelim();
                    if (message.selectedOptionIndex != null && Object.hasOwnProperty.call(message, "selectedOptionIndex"))
                        writer.uint32(64).uint32(message.selectedOptionIndex);
                    return writer;
                };

                BamlValueUnionVariant.encodeDelimited = function encodeDelimited(message, writer) {
                    return this.encode(message, writer && writer.len ? writer.fork() : writer).ldelim();
                };

                BamlValueUnionVariant.decode = function decode(reader, length, error, long) {
                    if (!(reader instanceof $Reader))
                        reader = $Reader.create(reader);
                    if (long === undefined)
                        long = 0;
                    if (long > $Reader.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let end = length === undefined ? reader.len : reader.pos + length, message = new $root.baml_bridge.cffi.v1.BamlValueUnionVariant();
                    while (reader.pos < end) {
                        let tag = reader.uint32();
                        if (tag === error)
                            break;
                        switch (tag >>> 3) {
                        case 1: {
                                message.name = reader.string();
                                break;
                            }
                        case 2: {
                                message.isOptional = reader.bool();
                                break;
                            }
                        case 3: {
                                message.isSinglePattern = reader.bool();
                                break;
                            }
                        case 4: {
                                message.selfType = $root.baml_bridge.cffi.v1.BamlTy.decode(reader, reader.uint32(), undefined, long + 1);
                                break;
                            }
                        case 5: {
                                message.valueOptionName = reader.string();
                                break;
                            }
                        case 6: {
                                message.value = $root.baml_bridge.cffi.v1.BamlOutboundValue.decode(reader, reader.uint32(), undefined, long + 1);
                                break;
                            }
                        case 8: {
                                message.selectedOptionIndex = reader.uint32();
                                break;
                            }
                        default:
                            reader.skipType(tag & 7, long);
                            break;
                        }
                    }
                    return message;
                };

                BamlValueUnionVariant.decodeDelimited = function decodeDelimited(reader) {
                    if (!(reader instanceof $Reader))
                        reader = new $Reader(reader);
                    return this.decode(reader, reader.uint32());
                };

                BamlValueUnionVariant.verify = function verify(message, long) {
                    if (typeof message !== "object" || message === null)
                        return "object expected";
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        return "maximum nesting depth exceeded";
                    let properties = {};
                    if (message.name != null && message.hasOwnProperty("name"))
                        if (!$util.isString(message.name))
                            return "name: string expected";
                    if (message.isOptional != null && message.hasOwnProperty("isOptional"))
                        if (typeof message.isOptional !== "boolean")
                            return "isOptional: boolean expected";
                    if (message.isSinglePattern != null && message.hasOwnProperty("isSinglePattern"))
                        if (typeof message.isSinglePattern !== "boolean")
                            return "isSinglePattern: boolean expected";
                    if (message.selfType != null && message.hasOwnProperty("selfType")) {
                        let error = $root.baml_bridge.cffi.v1.BamlTy.verify(message.selfType, long + 1);
                        if (error)
                            return "selfType." + error;
                    }
                    if (message.valueOptionName != null && message.hasOwnProperty("valueOptionName"))
                        if (!$util.isString(message.valueOptionName))
                            return "valueOptionName: string expected";
                    if (message.value != null && message.hasOwnProperty("value")) {
                        let error = $root.baml_bridge.cffi.v1.BamlOutboundValue.verify(message.value, long + 1);
                        if (error)
                            return "value." + error;
                    }
                    if (message.selectedOptionIndex != null && message.hasOwnProperty("selectedOptionIndex")) {
                        properties._selectedOptionIndex = 1;
                        if (!$util.isInteger(message.selectedOptionIndex))
                            return "selectedOptionIndex: integer expected";
                    }
                    return null;
                };

                BamlValueUnionVariant.fromObject = function fromObject(object, long) {
                    if (object instanceof $root.baml_bridge.cffi.v1.BamlValueUnionVariant)
                        return object;
                    if (!$util.isObject(object))
                        throw TypeError(".baml_bridge.cffi.v1.BamlValueUnionVariant: object expected");
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let message = new $root.baml_bridge.cffi.v1.BamlValueUnionVariant();
                    if (object.name != null)
                        message.name = String(object.name);
                    if (object.isOptional != null)
                        message.isOptional = Boolean(object.isOptional);
                    if (object.isSinglePattern != null)
                        message.isSinglePattern = Boolean(object.isSinglePattern);
                    if (object.selfType != null) {
                        if (!$util.isObject(object.selfType))
                            throw TypeError(".baml_bridge.cffi.v1.BamlValueUnionVariant.selfType: object expected");
                        message.selfType = $root.baml_bridge.cffi.v1.BamlTy.fromObject(object.selfType, long + 1);
                    }
                    if (object.valueOptionName != null)
                        message.valueOptionName = String(object.valueOptionName);
                    if (object.value != null) {
                        if (!$util.isObject(object.value))
                            throw TypeError(".baml_bridge.cffi.v1.BamlValueUnionVariant.value: object expected");
                        message.value = $root.baml_bridge.cffi.v1.BamlOutboundValue.fromObject(object.value, long + 1);
                    }
                    if (object.selectedOptionIndex != null)
                        message.selectedOptionIndex = object.selectedOptionIndex >>> 0;
                    return message;
                };

                BamlValueUnionVariant.toObject = function toObject(message, options, q) {
                    if (!options)
                        options = {};
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    let object = {};
                    if (options.defaults) {
                        object.name = "";
                        object.isOptional = false;
                        object.isSinglePattern = false;
                        object.selfType = null;
                        object.valueOptionName = "";
                        object.value = null;
                    }
                    if (message.name != null && message.hasOwnProperty("name"))
                        object.name = message.name;
                    if (message.isOptional != null && message.hasOwnProperty("isOptional"))
                        object.isOptional = message.isOptional;
                    if (message.isSinglePattern != null && message.hasOwnProperty("isSinglePattern"))
                        object.isSinglePattern = message.isSinglePattern;
                    if (message.selfType != null && message.hasOwnProperty("selfType"))
                        object.selfType = $root.baml_bridge.cffi.v1.BamlTy.toObject(message.selfType, options, q + 1);
                    if (message.valueOptionName != null && message.hasOwnProperty("valueOptionName"))
                        object.valueOptionName = message.valueOptionName;
                    if (message.value != null && message.hasOwnProperty("value"))
                        object.value = $root.baml_bridge.cffi.v1.BamlOutboundValue.toObject(message.value, options, q + 1);
                    if (message.selectedOptionIndex != null && message.hasOwnProperty("selectedOptionIndex")) {
                        object.selectedOptionIndex = message.selectedOptionIndex;
                        if (options.oneofs)
                            object._selectedOptionIndex = "selectedOptionIndex";
                    }
                    return object;
                };

                BamlValueUnionVariant.prototype.toJSON = function toJSON() {
                    return this.constructor.toObject(this, $protobuf.util.toJSONOptions);
                };

                BamlValueUnionVariant.getTypeUrl = function getTypeUrl(typeUrlPrefix) {
                    if (typeUrlPrefix === undefined) {
                        typeUrlPrefix = "type.googleapis.com";
                    }
                    return typeUrlPrefix + "/baml_bridge.cffi.v1.BamlValueUnionVariant";
                };

                return BamlValueUnionVariant;
            })();

            v1.MediaTypeEnum = (function() {
                const valuesById = {}, values = Object.create(valuesById);
                values[valuesById[0] = "MEDIA_TYPE_UNSPECIFIED"] = 0;
                values[valuesById[1] = "IMAGE"] = 1;
                values[valuesById[2] = "AUDIO"] = 2;
                values[valuesById[3] = "PDF"] = 3;
                values[valuesById[4] = "VIDEO"] = 4;
                return values;
            })();

            v1.BamlValueMedia = (function() {

                function BamlValueMedia(properties) {
                    if (properties)
                        for (let keys = Object.keys(properties), i = 0; i < keys.length; ++i)
                            if (properties[keys[i]] != null && keys[i] !== "__proto__")
                                this[keys[i]] = properties[keys[i]];
                }

                BamlValueMedia.prototype.media = 0;

                BamlValueMedia.prototype.mimeType = null;

                BamlValueMedia.prototype.url = null;

                BamlValueMedia.prototype.base64 = null;

                BamlValueMedia.prototype.fileContent = null;

                let $oneOfFields;

                Object.defineProperty(BamlValueMedia.prototype, "_mimeType", {
                    get: $util.oneOfGetter($oneOfFields = ["mimeType"]),
                    set: $util.oneOfSetter($oneOfFields)
                });

                Object.defineProperty(BamlValueMedia.prototype, "value", {
                    get: $util.oneOfGetter($oneOfFields = ["url", "base64", "fileContent"]),
                    set: $util.oneOfSetter($oneOfFields)
                });

                BamlValueMedia.create = function create(properties) {
                    return new BamlValueMedia(properties);
                };

                BamlValueMedia.encode = function encode(message, writer, q) {
                    if (!writer)
                        writer = $Writer.create();
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    if (message.media != null && Object.hasOwnProperty.call(message, "media"))
                        writer.uint32(8).int32(message.media);
                    if (message.mimeType != null && Object.hasOwnProperty.call(message, "mimeType"))
                        writer.uint32(18).string(message.mimeType);
                    if (message.url != null && Object.hasOwnProperty.call(message, "url"))
                        writer.uint32(26).string(message.url);
                    if (message.base64 != null && Object.hasOwnProperty.call(message, "base64"))
                        writer.uint32(34).string(message.base64);
                    if (message.fileContent != null && Object.hasOwnProperty.call(message, "fileContent"))
                        $root.baml_bridge.cffi.v1.BamlValueMediaFileContent.encode(message.fileContent, writer.uint32(50).fork(), q + 1).ldelim();
                    return writer;
                };

                BamlValueMedia.encodeDelimited = function encodeDelimited(message, writer) {
                    return this.encode(message, writer && writer.len ? writer.fork() : writer).ldelim();
                };

                BamlValueMedia.decode = function decode(reader, length, error, long) {
                    if (!(reader instanceof $Reader))
                        reader = $Reader.create(reader);
                    if (long === undefined)
                        long = 0;
                    if (long > $Reader.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let end = length === undefined ? reader.len : reader.pos + length, message = new $root.baml_bridge.cffi.v1.BamlValueMedia();
                    while (reader.pos < end) {
                        let tag = reader.uint32();
                        if (tag === error)
                            break;
                        switch (tag >>> 3) {
                        case 1: {
                                message.media = reader.int32();
                                break;
                            }
                        case 2: {
                                message.mimeType = reader.string();
                                break;
                            }
                        case 3: {
                                message.url = reader.string();
                                break;
                            }
                        case 4: {
                                message.base64 = reader.string();
                                break;
                            }
                        case 6: {
                                message.fileContent = $root.baml_bridge.cffi.v1.BamlValueMediaFileContent.decode(reader, reader.uint32(), undefined, long + 1);
                                break;
                            }
                        default:
                            reader.skipType(tag & 7, long);
                            break;
                        }
                    }
                    return message;
                };

                BamlValueMedia.decodeDelimited = function decodeDelimited(reader) {
                    if (!(reader instanceof $Reader))
                        reader = new $Reader(reader);
                    return this.decode(reader, reader.uint32());
                };

                BamlValueMedia.verify = function verify(message, long) {
                    if (typeof message !== "object" || message === null)
                        return "object expected";
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        return "maximum nesting depth exceeded";
                    let properties = {};
                    if (message.media != null && message.hasOwnProperty("media"))
                        switch (message.media) {
                        default:
                            return "media: enum value expected";
                        case 0:
                        case 1:
                        case 2:
                        case 3:
                        case 4:
                            break;
                        }
                    if (message.mimeType != null && message.hasOwnProperty("mimeType")) {
                        properties._mimeType = 1;
                        if (!$util.isString(message.mimeType))
                            return "mimeType: string expected";
                    }
                    if (message.url != null && message.hasOwnProperty("url")) {
                        properties.value = 1;
                        if (!$util.isString(message.url))
                            return "url: string expected";
                    }
                    if (message.base64 != null && message.hasOwnProperty("base64")) {
                        if (properties.value === 1)
                            return "value: multiple values";
                        properties.value = 1;
                        if (!$util.isString(message.base64))
                            return "base64: string expected";
                    }
                    if (message.fileContent != null && message.hasOwnProperty("fileContent")) {
                        if (properties.value === 1)
                            return "value: multiple values";
                        properties.value = 1;
                        {
                            let error = $root.baml_bridge.cffi.v1.BamlValueMediaFileContent.verify(message.fileContent, long + 1);
                            if (error)
                                return "fileContent." + error;
                        }
                    }
                    return null;
                };

                BamlValueMedia.fromObject = function fromObject(object, long) {
                    if (object instanceof $root.baml_bridge.cffi.v1.BamlValueMedia)
                        return object;
                    if (!$util.isObject(object))
                        throw TypeError(".baml_bridge.cffi.v1.BamlValueMedia: object expected");
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let message = new $root.baml_bridge.cffi.v1.BamlValueMedia();
                    switch (object.media) {
                    default:
                        if (typeof object.media === "number") {
                            message.media = object.media;
                            break;
                        }
                        break;
                    case "MEDIA_TYPE_UNSPECIFIED":
                    case 0:
                        message.media = 0;
                        break;
                    case "IMAGE":
                    case 1:
                        message.media = 1;
                        break;
                    case "AUDIO":
                    case 2:
                        message.media = 2;
                        break;
                    case "PDF":
                    case 3:
                        message.media = 3;
                        break;
                    case "VIDEO":
                    case 4:
                        message.media = 4;
                        break;
                    }
                    if (object.mimeType != null)
                        message.mimeType = String(object.mimeType);
                    if (object.url != null)
                        message.url = String(object.url);
                    if (object.base64 != null)
                        message.base64 = String(object.base64);
                    if (object.fileContent != null) {
                        if (!$util.isObject(object.fileContent))
                            throw TypeError(".baml_bridge.cffi.v1.BamlValueMedia.fileContent: object expected");
                        message.fileContent = $root.baml_bridge.cffi.v1.BamlValueMediaFileContent.fromObject(object.fileContent, long + 1);
                    }
                    return message;
                };

                BamlValueMedia.toObject = function toObject(message, options, q) {
                    if (!options)
                        options = {};
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    let object = {};
                    if (options.defaults)
                        object.media = options.enums === String ? "MEDIA_TYPE_UNSPECIFIED" : 0;
                    if (message.media != null && message.hasOwnProperty("media"))
                        object.media = options.enums === String ? $root.baml_bridge.cffi.v1.MediaTypeEnum[message.media] === undefined ? message.media : $root.baml_bridge.cffi.v1.MediaTypeEnum[message.media] : message.media;
                    if (message.mimeType != null && message.hasOwnProperty("mimeType")) {
                        object.mimeType = message.mimeType;
                        if (options.oneofs)
                            object._mimeType = "mimeType";
                    }
                    if (message.url != null && message.hasOwnProperty("url")) {
                        object.url = message.url;
                        if (options.oneofs)
                            object.value = "url";
                    }
                    if (message.base64 != null && message.hasOwnProperty("base64")) {
                        object.base64 = message.base64;
                        if (options.oneofs)
                            object.value = "base64";
                    }
                    if (message.fileContent != null && message.hasOwnProperty("fileContent")) {
                        object.fileContent = $root.baml_bridge.cffi.v1.BamlValueMediaFileContent.toObject(message.fileContent, options, q + 1);
                        if (options.oneofs)
                            object.value = "fileContent";
                    }
                    return object;
                };

                BamlValueMedia.prototype.toJSON = function toJSON() {
                    return this.constructor.toObject(this, $protobuf.util.toJSONOptions);
                };

                BamlValueMedia.getTypeUrl = function getTypeUrl(typeUrlPrefix) {
                    if (typeUrlPrefix === undefined) {
                        typeUrlPrefix = "type.googleapis.com";
                    }
                    return typeUrlPrefix + "/baml_bridge.cffi.v1.BamlValueMedia";
                };

                return BamlValueMedia;
            })();

            v1.BamlValueMediaFileContent = (function() {

                function BamlValueMediaFileContent(properties) {
                    if (properties)
                        for (let keys = Object.keys(properties), i = 0; i < keys.length; ++i)
                            if (properties[keys[i]] != null && keys[i] !== "__proto__")
                                this[keys[i]] = properties[keys[i]];
                }

                BamlValueMediaFileContent.prototype.name = "";

                BamlValueMediaFileContent.prototype.base64 = "";

                BamlValueMediaFileContent.create = function create(properties) {
                    return new BamlValueMediaFileContent(properties);
                };

                BamlValueMediaFileContent.encode = function encode(message, writer, q) {
                    if (!writer)
                        writer = $Writer.create();
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    if (message.name != null && Object.hasOwnProperty.call(message, "name"))
                        writer.uint32(10).string(message.name);
                    if (message.base64 != null && Object.hasOwnProperty.call(message, "base64"))
                        writer.uint32(18).string(message.base64);
                    return writer;
                };

                BamlValueMediaFileContent.encodeDelimited = function encodeDelimited(message, writer) {
                    return this.encode(message, writer && writer.len ? writer.fork() : writer).ldelim();
                };

                BamlValueMediaFileContent.decode = function decode(reader, length, error, long) {
                    if (!(reader instanceof $Reader))
                        reader = $Reader.create(reader);
                    if (long === undefined)
                        long = 0;
                    if (long > $Reader.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let end = length === undefined ? reader.len : reader.pos + length, message = new $root.baml_bridge.cffi.v1.BamlValueMediaFileContent();
                    while (reader.pos < end) {
                        let tag = reader.uint32();
                        if (tag === error)
                            break;
                        switch (tag >>> 3) {
                        case 1: {
                                message.name = reader.string();
                                break;
                            }
                        case 2: {
                                message.base64 = reader.string();
                                break;
                            }
                        default:
                            reader.skipType(tag & 7, long);
                            break;
                        }
                    }
                    return message;
                };

                BamlValueMediaFileContent.decodeDelimited = function decodeDelimited(reader) {
                    if (!(reader instanceof $Reader))
                        reader = new $Reader(reader);
                    return this.decode(reader, reader.uint32());
                };

                BamlValueMediaFileContent.verify = function verify(message, long) {
                    if (typeof message !== "object" || message === null)
                        return "object expected";
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        return "maximum nesting depth exceeded";
                    if (message.name != null && message.hasOwnProperty("name"))
                        if (!$util.isString(message.name))
                            return "name: string expected";
                    if (message.base64 != null && message.hasOwnProperty("base64"))
                        if (!$util.isString(message.base64))
                            return "base64: string expected";
                    return null;
                };

                BamlValueMediaFileContent.fromObject = function fromObject(object, long) {
                    if (object instanceof $root.baml_bridge.cffi.v1.BamlValueMediaFileContent)
                        return object;
                    if (!$util.isObject(object))
                        throw TypeError(".baml_bridge.cffi.v1.BamlValueMediaFileContent: object expected");
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let message = new $root.baml_bridge.cffi.v1.BamlValueMediaFileContent();
                    if (object.name != null)
                        message.name = String(object.name);
                    if (object.base64 != null)
                        message.base64 = String(object.base64);
                    return message;
                };

                BamlValueMediaFileContent.toObject = function toObject(message, options, q) {
                    if (!options)
                        options = {};
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    let object = {};
                    if (options.defaults) {
                        object.name = "";
                        object.base64 = "";
                    }
                    if (message.name != null && message.hasOwnProperty("name"))
                        object.name = message.name;
                    if (message.base64 != null && message.hasOwnProperty("base64"))
                        object.base64 = message.base64;
                    return object;
                };

                BamlValueMediaFileContent.prototype.toJSON = function toJSON() {
                    return this.constructor.toObject(this, $protobuf.util.toJSONOptions);
                };

                BamlValueMediaFileContent.getTypeUrl = function getTypeUrl(typeUrlPrefix) {
                    if (typeUrlPrefix === undefined) {
                        typeUrlPrefix = "type.googleapis.com";
                    }
                    return typeUrlPrefix + "/baml_bridge.cffi.v1.BamlValueMediaFileContent";
                };

                return BamlValueMediaFileContent;
            })();

            v1.BamlValuePromptAst = (function() {

                function BamlValuePromptAst(properties) {
                    if (properties)
                        for (let keys = Object.keys(properties), i = 0; i < keys.length; ++i)
                            if (properties[keys[i]] != null && keys[i] !== "__proto__")
                                this[keys[i]] = properties[keys[i]];
                }

                BamlValuePromptAst.prototype.simple = null;

                BamlValuePromptAst.prototype.message = null;

                BamlValuePromptAst.prototype.multiple = null;

                let $oneOfFields;

                Object.defineProperty(BamlValuePromptAst.prototype, "value", {
                    get: $util.oneOfGetter($oneOfFields = ["simple", "message", "multiple"]),
                    set: $util.oneOfSetter($oneOfFields)
                });

                BamlValuePromptAst.create = function create(properties) {
                    return new BamlValuePromptAst(properties);
                };

                BamlValuePromptAst.encode = function encode(message, writer, q) {
                    if (!writer)
                        writer = $Writer.create();
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    if (message.simple != null && Object.hasOwnProperty.call(message, "simple"))
                        $root.baml_bridge.cffi.v1.BamlValuePromptAstSimple.encode(message.simple, writer.uint32(10).fork(), q + 1).ldelim();
                    if (message.message != null && Object.hasOwnProperty.call(message, "message"))
                        $root.baml_bridge.cffi.v1.BamlValuePromptAstMessage.encode(message.message, writer.uint32(18).fork(), q + 1).ldelim();
                    if (message.multiple != null && Object.hasOwnProperty.call(message, "multiple"))
                        $root.baml_bridge.cffi.v1.BamlValuePromptAstMultiple.encode(message.multiple, writer.uint32(26).fork(), q + 1).ldelim();
                    return writer;
                };

                BamlValuePromptAst.encodeDelimited = function encodeDelimited(message, writer) {
                    return this.encode(message, writer && writer.len ? writer.fork() : writer).ldelim();
                };

                BamlValuePromptAst.decode = function decode(reader, length, error, long) {
                    if (!(reader instanceof $Reader))
                        reader = $Reader.create(reader);
                    if (long === undefined)
                        long = 0;
                    if (long > $Reader.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let end = length === undefined ? reader.len : reader.pos + length, message = new $root.baml_bridge.cffi.v1.BamlValuePromptAst();
                    while (reader.pos < end) {
                        let tag = reader.uint32();
                        if (tag === error)
                            break;
                        switch (tag >>> 3) {
                        case 1: {
                                message.simple = $root.baml_bridge.cffi.v1.BamlValuePromptAstSimple.decode(reader, reader.uint32(), undefined, long + 1);
                                break;
                            }
                        case 2: {
                                message.message = $root.baml_bridge.cffi.v1.BamlValuePromptAstMessage.decode(reader, reader.uint32(), undefined, long + 1);
                                break;
                            }
                        case 3: {
                                message.multiple = $root.baml_bridge.cffi.v1.BamlValuePromptAstMultiple.decode(reader, reader.uint32(), undefined, long + 1);
                                break;
                            }
                        default:
                            reader.skipType(tag & 7, long);
                            break;
                        }
                    }
                    return message;
                };

                BamlValuePromptAst.decodeDelimited = function decodeDelimited(reader) {
                    if (!(reader instanceof $Reader))
                        reader = new $Reader(reader);
                    return this.decode(reader, reader.uint32());
                };

                BamlValuePromptAst.verify = function verify(message, long) {
                    if (typeof message !== "object" || message === null)
                        return "object expected";
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        return "maximum nesting depth exceeded";
                    let properties = {};
                    if (message.simple != null && message.hasOwnProperty("simple")) {
                        properties.value = 1;
                        {
                            let error = $root.baml_bridge.cffi.v1.BamlValuePromptAstSimple.verify(message.simple, long + 1);
                            if (error)
                                return "simple." + error;
                        }
                    }
                    if (message.message != null && message.hasOwnProperty("message")) {
                        if (properties.value === 1)
                            return "value: multiple values";
                        properties.value = 1;
                        {
                            let error = $root.baml_bridge.cffi.v1.BamlValuePromptAstMessage.verify(message.message, long + 1);
                            if (error)
                                return "message." + error;
                        }
                    }
                    if (message.multiple != null && message.hasOwnProperty("multiple")) {
                        if (properties.value === 1)
                            return "value: multiple values";
                        properties.value = 1;
                        {
                            let error = $root.baml_bridge.cffi.v1.BamlValuePromptAstMultiple.verify(message.multiple, long + 1);
                            if (error)
                                return "multiple." + error;
                        }
                    }
                    return null;
                };

                BamlValuePromptAst.fromObject = function fromObject(object, long) {
                    if (object instanceof $root.baml_bridge.cffi.v1.BamlValuePromptAst)
                        return object;
                    if (!$util.isObject(object))
                        throw TypeError(".baml_bridge.cffi.v1.BamlValuePromptAst: object expected");
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let message = new $root.baml_bridge.cffi.v1.BamlValuePromptAst();
                    if (object.simple != null) {
                        if (!$util.isObject(object.simple))
                            throw TypeError(".baml_bridge.cffi.v1.BamlValuePromptAst.simple: object expected");
                        message.simple = $root.baml_bridge.cffi.v1.BamlValuePromptAstSimple.fromObject(object.simple, long + 1);
                    }
                    if (object.message != null) {
                        if (!$util.isObject(object.message))
                            throw TypeError(".baml_bridge.cffi.v1.BamlValuePromptAst.message: object expected");
                        message.message = $root.baml_bridge.cffi.v1.BamlValuePromptAstMessage.fromObject(object.message, long + 1);
                    }
                    if (object.multiple != null) {
                        if (!$util.isObject(object.multiple))
                            throw TypeError(".baml_bridge.cffi.v1.BamlValuePromptAst.multiple: object expected");
                        message.multiple = $root.baml_bridge.cffi.v1.BamlValuePromptAstMultiple.fromObject(object.multiple, long + 1);
                    }
                    return message;
                };

                BamlValuePromptAst.toObject = function toObject(message, options, q) {
                    if (!options)
                        options = {};
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    let object = {};
                    if (message.simple != null && message.hasOwnProperty("simple")) {
                        object.simple = $root.baml_bridge.cffi.v1.BamlValuePromptAstSimple.toObject(message.simple, options, q + 1);
                        if (options.oneofs)
                            object.value = "simple";
                    }
                    if (message.message != null && message.hasOwnProperty("message")) {
                        object.message = $root.baml_bridge.cffi.v1.BamlValuePromptAstMessage.toObject(message.message, options, q + 1);
                        if (options.oneofs)
                            object.value = "message";
                    }
                    if (message.multiple != null && message.hasOwnProperty("multiple")) {
                        object.multiple = $root.baml_bridge.cffi.v1.BamlValuePromptAstMultiple.toObject(message.multiple, options, q + 1);
                        if (options.oneofs)
                            object.value = "multiple";
                    }
                    return object;
                };

                BamlValuePromptAst.prototype.toJSON = function toJSON() {
                    return this.constructor.toObject(this, $protobuf.util.toJSONOptions);
                };

                BamlValuePromptAst.getTypeUrl = function getTypeUrl(typeUrlPrefix) {
                    if (typeUrlPrefix === undefined) {
                        typeUrlPrefix = "type.googleapis.com";
                    }
                    return typeUrlPrefix + "/baml_bridge.cffi.v1.BamlValuePromptAst";
                };

                return BamlValuePromptAst;
            })();

            v1.BamlValuePromptAstMessage = (function() {

                function BamlValuePromptAstMessage(properties) {
                    if (properties)
                        for (let keys = Object.keys(properties), i = 0; i < keys.length; ++i)
                            if (properties[keys[i]] != null && keys[i] !== "__proto__")
                                this[keys[i]] = properties[keys[i]];
                }

                BamlValuePromptAstMessage.prototype.role = "";

                BamlValuePromptAstMessage.prototype.content = null;

                BamlValuePromptAstMessage.prototype.metadataAsJson = "";

                BamlValuePromptAstMessage.create = function create(properties) {
                    return new BamlValuePromptAstMessage(properties);
                };

                BamlValuePromptAstMessage.encode = function encode(message, writer, q) {
                    if (!writer)
                        writer = $Writer.create();
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    if (message.role != null && Object.hasOwnProperty.call(message, "role"))
                        writer.uint32(10).string(message.role);
                    if (message.content != null && Object.hasOwnProperty.call(message, "content"))
                        $root.baml_bridge.cffi.v1.BamlValuePromptAstSimple.encode(message.content, writer.uint32(18).fork(), q + 1).ldelim();
                    if (message.metadataAsJson != null && Object.hasOwnProperty.call(message, "metadataAsJson"))
                        writer.uint32(26).string(message.metadataAsJson);
                    return writer;
                };

                BamlValuePromptAstMessage.encodeDelimited = function encodeDelimited(message, writer) {
                    return this.encode(message, writer && writer.len ? writer.fork() : writer).ldelim();
                };

                BamlValuePromptAstMessage.decode = function decode(reader, length, error, long) {
                    if (!(reader instanceof $Reader))
                        reader = $Reader.create(reader);
                    if (long === undefined)
                        long = 0;
                    if (long > $Reader.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let end = length === undefined ? reader.len : reader.pos + length, message = new $root.baml_bridge.cffi.v1.BamlValuePromptAstMessage();
                    while (reader.pos < end) {
                        let tag = reader.uint32();
                        if (tag === error)
                            break;
                        switch (tag >>> 3) {
                        case 1: {
                                message.role = reader.string();
                                break;
                            }
                        case 2: {
                                message.content = $root.baml_bridge.cffi.v1.BamlValuePromptAstSimple.decode(reader, reader.uint32(), undefined, long + 1);
                                break;
                            }
                        case 3: {
                                message.metadataAsJson = reader.string();
                                break;
                            }
                        default:
                            reader.skipType(tag & 7, long);
                            break;
                        }
                    }
                    return message;
                };

                BamlValuePromptAstMessage.decodeDelimited = function decodeDelimited(reader) {
                    if (!(reader instanceof $Reader))
                        reader = new $Reader(reader);
                    return this.decode(reader, reader.uint32());
                };

                BamlValuePromptAstMessage.verify = function verify(message, long) {
                    if (typeof message !== "object" || message === null)
                        return "object expected";
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        return "maximum nesting depth exceeded";
                    if (message.role != null && message.hasOwnProperty("role"))
                        if (!$util.isString(message.role))
                            return "role: string expected";
                    if (message.content != null && message.hasOwnProperty("content")) {
                        let error = $root.baml_bridge.cffi.v1.BamlValuePromptAstSimple.verify(message.content, long + 1);
                        if (error)
                            return "content." + error;
                    }
                    if (message.metadataAsJson != null && message.hasOwnProperty("metadataAsJson"))
                        if (!$util.isString(message.metadataAsJson))
                            return "metadataAsJson: string expected";
                    return null;
                };

                BamlValuePromptAstMessage.fromObject = function fromObject(object, long) {
                    if (object instanceof $root.baml_bridge.cffi.v1.BamlValuePromptAstMessage)
                        return object;
                    if (!$util.isObject(object))
                        throw TypeError(".baml_bridge.cffi.v1.BamlValuePromptAstMessage: object expected");
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let message = new $root.baml_bridge.cffi.v1.BamlValuePromptAstMessage();
                    if (object.role != null)
                        message.role = String(object.role);
                    if (object.content != null) {
                        if (!$util.isObject(object.content))
                            throw TypeError(".baml_bridge.cffi.v1.BamlValuePromptAstMessage.content: object expected");
                        message.content = $root.baml_bridge.cffi.v1.BamlValuePromptAstSimple.fromObject(object.content, long + 1);
                    }
                    if (object.metadataAsJson != null)
                        message.metadataAsJson = String(object.metadataAsJson);
                    return message;
                };

                BamlValuePromptAstMessage.toObject = function toObject(message, options, q) {
                    if (!options)
                        options = {};
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    let object = {};
                    if (options.defaults) {
                        object.role = "";
                        object.content = null;
                        object.metadataAsJson = "";
                    }
                    if (message.role != null && message.hasOwnProperty("role"))
                        object.role = message.role;
                    if (message.content != null && message.hasOwnProperty("content"))
                        object.content = $root.baml_bridge.cffi.v1.BamlValuePromptAstSimple.toObject(message.content, options, q + 1);
                    if (message.metadataAsJson != null && message.hasOwnProperty("metadataAsJson"))
                        object.metadataAsJson = message.metadataAsJson;
                    return object;
                };

                BamlValuePromptAstMessage.prototype.toJSON = function toJSON() {
                    return this.constructor.toObject(this, $protobuf.util.toJSONOptions);
                };

                BamlValuePromptAstMessage.getTypeUrl = function getTypeUrl(typeUrlPrefix) {
                    if (typeUrlPrefix === undefined) {
                        typeUrlPrefix = "type.googleapis.com";
                    }
                    return typeUrlPrefix + "/baml_bridge.cffi.v1.BamlValuePromptAstMessage";
                };

                return BamlValuePromptAstMessage;
            })();

            v1.BamlValuePromptAstMultiple = (function() {

                function BamlValuePromptAstMultiple(properties) {
                    this.items = [];
                    if (properties)
                        for (let keys = Object.keys(properties), i = 0; i < keys.length; ++i)
                            if (properties[keys[i]] != null && keys[i] !== "__proto__")
                                this[keys[i]] = properties[keys[i]];
                }

                BamlValuePromptAstMultiple.prototype.items = $util.emptyArray;

                BamlValuePromptAstMultiple.create = function create(properties) {
                    return new BamlValuePromptAstMultiple(properties);
                };

                BamlValuePromptAstMultiple.encode = function encode(message, writer, q) {
                    if (!writer)
                        writer = $Writer.create();
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    if (message.items != null && message.items.length)
                        for (let i = 0; i < message.items.length; ++i)
                            $root.baml_bridge.cffi.v1.BamlValuePromptAst.encode(message.items[i], writer.uint32(10).fork(), q + 1).ldelim();
                    return writer;
                };

                BamlValuePromptAstMultiple.encodeDelimited = function encodeDelimited(message, writer) {
                    return this.encode(message, writer && writer.len ? writer.fork() : writer).ldelim();
                };

                BamlValuePromptAstMultiple.decode = function decode(reader, length, error, long) {
                    if (!(reader instanceof $Reader))
                        reader = $Reader.create(reader);
                    if (long === undefined)
                        long = 0;
                    if (long > $Reader.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let end = length === undefined ? reader.len : reader.pos + length, message = new $root.baml_bridge.cffi.v1.BamlValuePromptAstMultiple();
                    while (reader.pos < end) {
                        let tag = reader.uint32();
                        if (tag === error)
                            break;
                        switch (tag >>> 3) {
                        case 1: {
                                if (!(message.items && message.items.length))
                                    message.items = [];
                                message.items.push($root.baml_bridge.cffi.v1.BamlValuePromptAst.decode(reader, reader.uint32(), undefined, long + 1));
                                break;
                            }
                        default:
                            reader.skipType(tag & 7, long);
                            break;
                        }
                    }
                    return message;
                };

                BamlValuePromptAstMultiple.decodeDelimited = function decodeDelimited(reader) {
                    if (!(reader instanceof $Reader))
                        reader = new $Reader(reader);
                    return this.decode(reader, reader.uint32());
                };

                BamlValuePromptAstMultiple.verify = function verify(message, long) {
                    if (typeof message !== "object" || message === null)
                        return "object expected";
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        return "maximum nesting depth exceeded";
                    if (message.items != null && message.hasOwnProperty("items")) {
                        if (!Array.isArray(message.items))
                            return "items: array expected";
                        for (let i = 0; i < message.items.length; ++i) {
                            let error = $root.baml_bridge.cffi.v1.BamlValuePromptAst.verify(message.items[i], long + 1);
                            if (error)
                                return "items." + error;
                        }
                    }
                    return null;
                };

                BamlValuePromptAstMultiple.fromObject = function fromObject(object, long) {
                    if (object instanceof $root.baml_bridge.cffi.v1.BamlValuePromptAstMultiple)
                        return object;
                    if (!$util.isObject(object))
                        throw TypeError(".baml_bridge.cffi.v1.BamlValuePromptAstMultiple: object expected");
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let message = new $root.baml_bridge.cffi.v1.BamlValuePromptAstMultiple();
                    if (object.items) {
                        if (!Array.isArray(object.items))
                            throw TypeError(".baml_bridge.cffi.v1.BamlValuePromptAstMultiple.items: array expected");
                        message.items = [];
                        for (let i = 0; i < object.items.length; ++i) {
                            if (!$util.isObject(object.items[i]))
                                throw TypeError(".baml_bridge.cffi.v1.BamlValuePromptAstMultiple.items: object expected");
                            message.items[i] = $root.baml_bridge.cffi.v1.BamlValuePromptAst.fromObject(object.items[i], long + 1);
                        }
                    }
                    return message;
                };

                BamlValuePromptAstMultiple.toObject = function toObject(message, options, q) {
                    if (!options)
                        options = {};
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    let object = {};
                    if (options.arrays || options.defaults)
                        object.items = [];
                    if (message.items && message.items.length) {
                        object.items = [];
                        for (let j = 0; j < message.items.length; ++j)
                            object.items[j] = $root.baml_bridge.cffi.v1.BamlValuePromptAst.toObject(message.items[j], options, q + 1);
                    }
                    return object;
                };

                BamlValuePromptAstMultiple.prototype.toJSON = function toJSON() {
                    return this.constructor.toObject(this, $protobuf.util.toJSONOptions);
                };

                BamlValuePromptAstMultiple.getTypeUrl = function getTypeUrl(typeUrlPrefix) {
                    if (typeUrlPrefix === undefined) {
                        typeUrlPrefix = "type.googleapis.com";
                    }
                    return typeUrlPrefix + "/baml_bridge.cffi.v1.BamlValuePromptAstMultiple";
                };

                return BamlValuePromptAstMultiple;
            })();

            v1.BamlValuePromptAstSimple = (function() {

                function BamlValuePromptAstSimple(properties) {
                    if (properties)
                        for (let keys = Object.keys(properties), i = 0; i < keys.length; ++i)
                            if (properties[keys[i]] != null && keys[i] !== "__proto__")
                                this[keys[i]] = properties[keys[i]];
                }

                BamlValuePromptAstSimple.prototype.string = null;

                BamlValuePromptAstSimple.prototype.media = null;

                BamlValuePromptAstSimple.prototype.multiple = null;

                let $oneOfFields;

                Object.defineProperty(BamlValuePromptAstSimple.prototype, "value", {
                    get: $util.oneOfGetter($oneOfFields = ["string", "media", "multiple"]),
                    set: $util.oneOfSetter($oneOfFields)
                });

                BamlValuePromptAstSimple.create = function create(properties) {
                    return new BamlValuePromptAstSimple(properties);
                };

                BamlValuePromptAstSimple.encode = function encode(message, writer, q) {
                    if (!writer)
                        writer = $Writer.create();
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    if (message.string != null && Object.hasOwnProperty.call(message, "string"))
                        writer.uint32(10).string(message.string);
                    if (message.media != null && Object.hasOwnProperty.call(message, "media"))
                        $root.baml_bridge.cffi.v1.BamlValueMedia.encode(message.media, writer.uint32(18).fork(), q + 1).ldelim();
                    if (message.multiple != null && Object.hasOwnProperty.call(message, "multiple"))
                        $root.baml_bridge.cffi.v1.BamlValuePromptAstSimpleMultiple.encode(message.multiple, writer.uint32(26).fork(), q + 1).ldelim();
                    return writer;
                };

                BamlValuePromptAstSimple.encodeDelimited = function encodeDelimited(message, writer) {
                    return this.encode(message, writer && writer.len ? writer.fork() : writer).ldelim();
                };

                BamlValuePromptAstSimple.decode = function decode(reader, length, error, long) {
                    if (!(reader instanceof $Reader))
                        reader = $Reader.create(reader);
                    if (long === undefined)
                        long = 0;
                    if (long > $Reader.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let end = length === undefined ? reader.len : reader.pos + length, message = new $root.baml_bridge.cffi.v1.BamlValuePromptAstSimple();
                    while (reader.pos < end) {
                        let tag = reader.uint32();
                        if (tag === error)
                            break;
                        switch (tag >>> 3) {
                        case 1: {
                                message.string = reader.string();
                                break;
                            }
                        case 2: {
                                message.media = $root.baml_bridge.cffi.v1.BamlValueMedia.decode(reader, reader.uint32(), undefined, long + 1);
                                break;
                            }
                        case 3: {
                                message.multiple = $root.baml_bridge.cffi.v1.BamlValuePromptAstSimpleMultiple.decode(reader, reader.uint32(), undefined, long + 1);
                                break;
                            }
                        default:
                            reader.skipType(tag & 7, long);
                            break;
                        }
                    }
                    return message;
                };

                BamlValuePromptAstSimple.decodeDelimited = function decodeDelimited(reader) {
                    if (!(reader instanceof $Reader))
                        reader = new $Reader(reader);
                    return this.decode(reader, reader.uint32());
                };

                BamlValuePromptAstSimple.verify = function verify(message, long) {
                    if (typeof message !== "object" || message === null)
                        return "object expected";
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        return "maximum nesting depth exceeded";
                    let properties = {};
                    if (message.string != null && message.hasOwnProperty("string")) {
                        properties.value = 1;
                        if (!$util.isString(message.string))
                            return "string: string expected";
                    }
                    if (message.media != null && message.hasOwnProperty("media")) {
                        if (properties.value === 1)
                            return "value: multiple values";
                        properties.value = 1;
                        {
                            let error = $root.baml_bridge.cffi.v1.BamlValueMedia.verify(message.media, long + 1);
                            if (error)
                                return "media." + error;
                        }
                    }
                    if (message.multiple != null && message.hasOwnProperty("multiple")) {
                        if (properties.value === 1)
                            return "value: multiple values";
                        properties.value = 1;
                        {
                            let error = $root.baml_bridge.cffi.v1.BamlValuePromptAstSimpleMultiple.verify(message.multiple, long + 1);
                            if (error)
                                return "multiple." + error;
                        }
                    }
                    return null;
                };

                BamlValuePromptAstSimple.fromObject = function fromObject(object, long) {
                    if (object instanceof $root.baml_bridge.cffi.v1.BamlValuePromptAstSimple)
                        return object;
                    if (!$util.isObject(object))
                        throw TypeError(".baml_bridge.cffi.v1.BamlValuePromptAstSimple: object expected");
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let message = new $root.baml_bridge.cffi.v1.BamlValuePromptAstSimple();
                    if (object.string != null)
                        message.string = String(object.string);
                    if (object.media != null) {
                        if (!$util.isObject(object.media))
                            throw TypeError(".baml_bridge.cffi.v1.BamlValuePromptAstSimple.media: object expected");
                        message.media = $root.baml_bridge.cffi.v1.BamlValueMedia.fromObject(object.media, long + 1);
                    }
                    if (object.multiple != null) {
                        if (!$util.isObject(object.multiple))
                            throw TypeError(".baml_bridge.cffi.v1.BamlValuePromptAstSimple.multiple: object expected");
                        message.multiple = $root.baml_bridge.cffi.v1.BamlValuePromptAstSimpleMultiple.fromObject(object.multiple, long + 1);
                    }
                    return message;
                };

                BamlValuePromptAstSimple.toObject = function toObject(message, options, q) {
                    if (!options)
                        options = {};
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    let object = {};
                    if (message.string != null && message.hasOwnProperty("string")) {
                        object.string = message.string;
                        if (options.oneofs)
                            object.value = "string";
                    }
                    if (message.media != null && message.hasOwnProperty("media")) {
                        object.media = $root.baml_bridge.cffi.v1.BamlValueMedia.toObject(message.media, options, q + 1);
                        if (options.oneofs)
                            object.value = "media";
                    }
                    if (message.multiple != null && message.hasOwnProperty("multiple")) {
                        object.multiple = $root.baml_bridge.cffi.v1.BamlValuePromptAstSimpleMultiple.toObject(message.multiple, options, q + 1);
                        if (options.oneofs)
                            object.value = "multiple";
                    }
                    return object;
                };

                BamlValuePromptAstSimple.prototype.toJSON = function toJSON() {
                    return this.constructor.toObject(this, $protobuf.util.toJSONOptions);
                };

                BamlValuePromptAstSimple.getTypeUrl = function getTypeUrl(typeUrlPrefix) {
                    if (typeUrlPrefix === undefined) {
                        typeUrlPrefix = "type.googleapis.com";
                    }
                    return typeUrlPrefix + "/baml_bridge.cffi.v1.BamlValuePromptAstSimple";
                };

                return BamlValuePromptAstSimple;
            })();

            v1.BamlValuePromptAstSimpleMultiple = (function() {

                function BamlValuePromptAstSimpleMultiple(properties) {
                    this.items = [];
                    if (properties)
                        for (let keys = Object.keys(properties), i = 0; i < keys.length; ++i)
                            if (properties[keys[i]] != null && keys[i] !== "__proto__")
                                this[keys[i]] = properties[keys[i]];
                }

                BamlValuePromptAstSimpleMultiple.prototype.items = $util.emptyArray;

                BamlValuePromptAstSimpleMultiple.create = function create(properties) {
                    return new BamlValuePromptAstSimpleMultiple(properties);
                };

                BamlValuePromptAstSimpleMultiple.encode = function encode(message, writer, q) {
                    if (!writer)
                        writer = $Writer.create();
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    if (message.items != null && message.items.length)
                        for (let i = 0; i < message.items.length; ++i)
                            $root.baml_bridge.cffi.v1.BamlValuePromptAstSimple.encode(message.items[i], writer.uint32(10).fork(), q + 1).ldelim();
                    return writer;
                };

                BamlValuePromptAstSimpleMultiple.encodeDelimited = function encodeDelimited(message, writer) {
                    return this.encode(message, writer && writer.len ? writer.fork() : writer).ldelim();
                };

                BamlValuePromptAstSimpleMultiple.decode = function decode(reader, length, error, long) {
                    if (!(reader instanceof $Reader))
                        reader = $Reader.create(reader);
                    if (long === undefined)
                        long = 0;
                    if (long > $Reader.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let end = length === undefined ? reader.len : reader.pos + length, message = new $root.baml_bridge.cffi.v1.BamlValuePromptAstSimpleMultiple();
                    while (reader.pos < end) {
                        let tag = reader.uint32();
                        if (tag === error)
                            break;
                        switch (tag >>> 3) {
                        case 1: {
                                if (!(message.items && message.items.length))
                                    message.items = [];
                                message.items.push($root.baml_bridge.cffi.v1.BamlValuePromptAstSimple.decode(reader, reader.uint32(), undefined, long + 1));
                                break;
                            }
                        default:
                            reader.skipType(tag & 7, long);
                            break;
                        }
                    }
                    return message;
                };

                BamlValuePromptAstSimpleMultiple.decodeDelimited = function decodeDelimited(reader) {
                    if (!(reader instanceof $Reader))
                        reader = new $Reader(reader);
                    return this.decode(reader, reader.uint32());
                };

                BamlValuePromptAstSimpleMultiple.verify = function verify(message, long) {
                    if (typeof message !== "object" || message === null)
                        return "object expected";
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        return "maximum nesting depth exceeded";
                    if (message.items != null && message.hasOwnProperty("items")) {
                        if (!Array.isArray(message.items))
                            return "items: array expected";
                        for (let i = 0; i < message.items.length; ++i) {
                            let error = $root.baml_bridge.cffi.v1.BamlValuePromptAstSimple.verify(message.items[i], long + 1);
                            if (error)
                                return "items." + error;
                        }
                    }
                    return null;
                };

                BamlValuePromptAstSimpleMultiple.fromObject = function fromObject(object, long) {
                    if (object instanceof $root.baml_bridge.cffi.v1.BamlValuePromptAstSimpleMultiple)
                        return object;
                    if (!$util.isObject(object))
                        throw TypeError(".baml_bridge.cffi.v1.BamlValuePromptAstSimpleMultiple: object expected");
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let message = new $root.baml_bridge.cffi.v1.BamlValuePromptAstSimpleMultiple();
                    if (object.items) {
                        if (!Array.isArray(object.items))
                            throw TypeError(".baml_bridge.cffi.v1.BamlValuePromptAstSimpleMultiple.items: array expected");
                        message.items = [];
                        for (let i = 0; i < object.items.length; ++i) {
                            if (!$util.isObject(object.items[i]))
                                throw TypeError(".baml_bridge.cffi.v1.BamlValuePromptAstSimpleMultiple.items: object expected");
                            message.items[i] = $root.baml_bridge.cffi.v1.BamlValuePromptAstSimple.fromObject(object.items[i], long + 1);
                        }
                    }
                    return message;
                };

                BamlValuePromptAstSimpleMultiple.toObject = function toObject(message, options, q) {
                    if (!options)
                        options = {};
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    let object = {};
                    if (options.arrays || options.defaults)
                        object.items = [];
                    if (message.items && message.items.length) {
                        object.items = [];
                        for (let j = 0; j < message.items.length; ++j)
                            object.items[j] = $root.baml_bridge.cffi.v1.BamlValuePromptAstSimple.toObject(message.items[j], options, q + 1);
                    }
                    return object;
                };

                BamlValuePromptAstSimpleMultiple.prototype.toJSON = function toJSON() {
                    return this.constructor.toObject(this, $protobuf.util.toJSONOptions);
                };

                BamlValuePromptAstSimpleMultiple.getTypeUrl = function getTypeUrl(typeUrlPrefix) {
                    if (typeUrlPrefix === undefined) {
                        typeUrlPrefix = "type.googleapis.com";
                    }
                    return typeUrlPrefix + "/baml_bridge.cffi.v1.BamlValuePromptAstSimpleMultiple";
                };

                return BamlValuePromptAstSimpleMultiple;
            })();

            v1.BamlToHostCall = (function() {

                function BamlToHostCall(properties) {
                    this.args = [];
                    if (properties)
                        for (let keys = Object.keys(properties), i = 0; i < keys.length; ++i)
                            if (properties[keys[i]] != null && keys[i] !== "__proto__")
                                this[keys[i]] = properties[keys[i]];
                }

                BamlToHostCall.prototype.args = $util.emptyArray;

                BamlToHostCall.create = function create(properties) {
                    return new BamlToHostCall(properties);
                };

                BamlToHostCall.encode = function encode(message, writer, q) {
                    if (!writer)
                        writer = $Writer.create();
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    if (message.args != null && message.args.length)
                        for (let i = 0; i < message.args.length; ++i)
                            $root.baml_bridge.cffi.v1.BamlToHostArg.encode(message.args[i], writer.uint32(10).fork(), q + 1).ldelim();
                    return writer;
                };

                BamlToHostCall.encodeDelimited = function encodeDelimited(message, writer) {
                    return this.encode(message, writer && writer.len ? writer.fork() : writer).ldelim();
                };

                BamlToHostCall.decode = function decode(reader, length, error, long) {
                    if (!(reader instanceof $Reader))
                        reader = $Reader.create(reader);
                    if (long === undefined)
                        long = 0;
                    if (long > $Reader.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let end = length === undefined ? reader.len : reader.pos + length, message = new $root.baml_bridge.cffi.v1.BamlToHostCall();
                    while (reader.pos < end) {
                        let tag = reader.uint32();
                        if (tag === error)
                            break;
                        switch (tag >>> 3) {
                        case 1: {
                                if (!(message.args && message.args.length))
                                    message.args = [];
                                message.args.push($root.baml_bridge.cffi.v1.BamlToHostArg.decode(reader, reader.uint32(), undefined, long + 1));
                                break;
                            }
                        default:
                            reader.skipType(tag & 7, long);
                            break;
                        }
                    }
                    return message;
                };

                BamlToHostCall.decodeDelimited = function decodeDelimited(reader) {
                    if (!(reader instanceof $Reader))
                        reader = new $Reader(reader);
                    return this.decode(reader, reader.uint32());
                };

                BamlToHostCall.verify = function verify(message, long) {
                    if (typeof message !== "object" || message === null)
                        return "object expected";
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        return "maximum nesting depth exceeded";
                    if (message.args != null && message.hasOwnProperty("args")) {
                        if (!Array.isArray(message.args))
                            return "args: array expected";
                        for (let i = 0; i < message.args.length; ++i) {
                            let error = $root.baml_bridge.cffi.v1.BamlToHostArg.verify(message.args[i], long + 1);
                            if (error)
                                return "args." + error;
                        }
                    }
                    return null;
                };

                BamlToHostCall.fromObject = function fromObject(object, long) {
                    if (object instanceof $root.baml_bridge.cffi.v1.BamlToHostCall)
                        return object;
                    if (!$util.isObject(object))
                        throw TypeError(".baml_bridge.cffi.v1.BamlToHostCall: object expected");
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let message = new $root.baml_bridge.cffi.v1.BamlToHostCall();
                    if (object.args) {
                        if (!Array.isArray(object.args))
                            throw TypeError(".baml_bridge.cffi.v1.BamlToHostCall.args: array expected");
                        message.args = [];
                        for (let i = 0; i < object.args.length; ++i) {
                            if (!$util.isObject(object.args[i]))
                                throw TypeError(".baml_bridge.cffi.v1.BamlToHostCall.args: object expected");
                            message.args[i] = $root.baml_bridge.cffi.v1.BamlToHostArg.fromObject(object.args[i], long + 1);
                        }
                    }
                    return message;
                };

                BamlToHostCall.toObject = function toObject(message, options, q) {
                    if (!options)
                        options = {};
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    let object = {};
                    if (options.arrays || options.defaults)
                        object.args = [];
                    if (message.args && message.args.length) {
                        object.args = [];
                        for (let j = 0; j < message.args.length; ++j)
                            object.args[j] = $root.baml_bridge.cffi.v1.BamlToHostArg.toObject(message.args[j], options, q + 1);
                    }
                    return object;
                };

                BamlToHostCall.prototype.toJSON = function toJSON() {
                    return this.constructor.toObject(this, $protobuf.util.toJSONOptions);
                };

                BamlToHostCall.getTypeUrl = function getTypeUrl(typeUrlPrefix) {
                    if (typeUrlPrefix === undefined) {
                        typeUrlPrefix = "type.googleapis.com";
                    }
                    return typeUrlPrefix + "/baml_bridge.cffi.v1.BamlToHostCall";
                };

                return BamlToHostCall;
            })();

            v1.HostInvocation = (function() {

                function HostInvocation(properties) {
                    if (properties)
                        for (let keys = Object.keys(properties), i = 0; i < keys.length; ++i)
                            if (properties[keys[i]] != null && keys[i] !== "__proto__")
                                this[keys[i]] = properties[keys[i]];
                }

                HostInvocation.prototype.hostValueKey = $util.Long ? $util.Long.fromBits(0,0,true) : 0;

                HostInvocation.prototype.callbackId = 0;

                HostInvocation.prototype.applicationArgs = $util.newBuffer([]);

                HostInvocation.prototype.effectiveState = $util.Long ? $util.Long.fromBits(0,0,true) : 0;

                HostInvocation.prototype.hostEnvironment = $util.Long ? $util.Long.fromBits(0,0,true) : 0;

                HostInvocation.prototype.cancel = null;

                HostInvocation.prototype.deadlineNs = null;

                let $oneOfFields;

                Object.defineProperty(HostInvocation.prototype, "_deadlineNs", {
                    get: $util.oneOfGetter($oneOfFields = ["deadlineNs"]),
                    set: $util.oneOfSetter($oneOfFields)
                });

                HostInvocation.create = function create(properties) {
                    return new HostInvocation(properties);
                };

                HostInvocation.encode = function encode(message, writer, q) {
                    if (!writer)
                        writer = $Writer.create();
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    if (message.hostValueKey != null && Object.hasOwnProperty.call(message, "hostValueKey"))
                        writer.uint32(8).uint64(message.hostValueKey);
                    if (message.callbackId != null && Object.hasOwnProperty.call(message, "callbackId"))
                        writer.uint32(16).uint32(message.callbackId);
                    if (message.applicationArgs != null && Object.hasOwnProperty.call(message, "applicationArgs"))
                        writer.uint32(26).bytes(message.applicationArgs);
                    if (message.effectiveState != null && Object.hasOwnProperty.call(message, "effectiveState"))
                        writer.uint32(32).uint64(message.effectiveState);
                    if (message.hostEnvironment != null && Object.hasOwnProperty.call(message, "hostEnvironment"))
                        writer.uint32(40).uint64(message.hostEnvironment);
                    if (message.cancel != null && Object.hasOwnProperty.call(message, "cancel"))
                        $root.baml_bridge.cffi.v1.BamlOutboundValue.encode(message.cancel, writer.uint32(50).fork(), q + 1).ldelim();
                    if (message.deadlineNs != null && Object.hasOwnProperty.call(message, "deadlineNs"))
                        writer.uint32(56).uint64(message.deadlineNs);
                    return writer;
                };

                HostInvocation.encodeDelimited = function encodeDelimited(message, writer) {
                    return this.encode(message, writer && writer.len ? writer.fork() : writer).ldelim();
                };

                HostInvocation.decode = function decode(reader, length, error, long) {
                    if (!(reader instanceof $Reader))
                        reader = $Reader.create(reader);
                    if (long === undefined)
                        long = 0;
                    if (long > $Reader.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let end = length === undefined ? reader.len : reader.pos + length, message = new $root.baml_bridge.cffi.v1.HostInvocation();
                    while (reader.pos < end) {
                        let tag = reader.uint32();
                        if (tag === error)
                            break;
                        switch (tag >>> 3) {
                        case 1: {
                                message.hostValueKey = reader.uint64();
                                break;
                            }
                        case 2: {
                                message.callbackId = reader.uint32();
                                break;
                            }
                        case 3: {
                                message.applicationArgs = reader.bytes();
                                break;
                            }
                        case 4: {
                                message.effectiveState = reader.uint64();
                                break;
                            }
                        case 5: {
                                message.hostEnvironment = reader.uint64();
                                break;
                            }
                        case 6: {
                                message.cancel = $root.baml_bridge.cffi.v1.BamlOutboundValue.decode(reader, reader.uint32(), undefined, long + 1);
                                break;
                            }
                        case 7: {
                                message.deadlineNs = reader.uint64();
                                break;
                            }
                        default:
                            reader.skipType(tag & 7, long);
                            break;
                        }
                    }
                    return message;
                };

                HostInvocation.decodeDelimited = function decodeDelimited(reader) {
                    if (!(reader instanceof $Reader))
                        reader = new $Reader(reader);
                    return this.decode(reader, reader.uint32());
                };

                HostInvocation.verify = function verify(message, long) {
                    if (typeof message !== "object" || message === null)
                        return "object expected";
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        return "maximum nesting depth exceeded";
                    let properties = {};
                    if (message.hostValueKey != null && message.hasOwnProperty("hostValueKey"))
                        if (!$util.isInteger(message.hostValueKey) && !(message.hostValueKey && $util.isInteger(message.hostValueKey.low) && $util.isInteger(message.hostValueKey.high)))
                            return "hostValueKey: integer|Long expected";
                    if (message.callbackId != null && message.hasOwnProperty("callbackId"))
                        if (!$util.isInteger(message.callbackId))
                            return "callbackId: integer expected";
                    if (message.applicationArgs != null && message.hasOwnProperty("applicationArgs"))
                        if (!(message.applicationArgs && typeof message.applicationArgs.length === "number" || $util.isString(message.applicationArgs)))
                            return "applicationArgs: buffer expected";
                    if (message.effectiveState != null && message.hasOwnProperty("effectiveState"))
                        if (!$util.isInteger(message.effectiveState) && !(message.effectiveState && $util.isInteger(message.effectiveState.low) && $util.isInteger(message.effectiveState.high)))
                            return "effectiveState: integer|Long expected";
                    if (message.hostEnvironment != null && message.hasOwnProperty("hostEnvironment"))
                        if (!$util.isInteger(message.hostEnvironment) && !(message.hostEnvironment && $util.isInteger(message.hostEnvironment.low) && $util.isInteger(message.hostEnvironment.high)))
                            return "hostEnvironment: integer|Long expected";
                    if (message.cancel != null && message.hasOwnProperty("cancel")) {
                        let error = $root.baml_bridge.cffi.v1.BamlOutboundValue.verify(message.cancel, long + 1);
                        if (error)
                            return "cancel." + error;
                    }
                    if (message.deadlineNs != null && message.hasOwnProperty("deadlineNs")) {
                        properties._deadlineNs = 1;
                        if (!$util.isInteger(message.deadlineNs) && !(message.deadlineNs && $util.isInteger(message.deadlineNs.low) && $util.isInteger(message.deadlineNs.high)))
                            return "deadlineNs: integer|Long expected";
                    }
                    return null;
                };

                HostInvocation.fromObject = function fromObject(object, long) {
                    if (object instanceof $root.baml_bridge.cffi.v1.HostInvocation)
                        return object;
                    if (!$util.isObject(object))
                        throw TypeError(".baml_bridge.cffi.v1.HostInvocation: object expected");
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let message = new $root.baml_bridge.cffi.v1.HostInvocation();
                    if (object.hostValueKey != null)
                        if ($util.Long)
                            message.hostValueKey = $util.Long.fromValue(object.hostValueKey, true);
                        else if (typeof object.hostValueKey === "string")
                            message.hostValueKey = parseInt(object.hostValueKey, 10);
                        else if (typeof object.hostValueKey === "number")
                            message.hostValueKey = object.hostValueKey;
                        else if (typeof object.hostValueKey === "object")
                            message.hostValueKey = new $util.LongBits(object.hostValueKey.low >>> 0, object.hostValueKey.high >>> 0).toNumber(true);
                    if (object.callbackId != null)
                        message.callbackId = object.callbackId >>> 0;
                    if (object.applicationArgs != null)
                        if (typeof object.applicationArgs === "string")
                            $util.base64.decode(object.applicationArgs, message.applicationArgs = $util.newBuffer($util.base64.length(object.applicationArgs)), 0);
                        else if (object.applicationArgs.length >= 0)
                            message.applicationArgs = object.applicationArgs;
                    if (object.effectiveState != null)
                        if ($util.Long)
                            message.effectiveState = $util.Long.fromValue(object.effectiveState, true);
                        else if (typeof object.effectiveState === "string")
                            message.effectiveState = parseInt(object.effectiveState, 10);
                        else if (typeof object.effectiveState === "number")
                            message.effectiveState = object.effectiveState;
                        else if (typeof object.effectiveState === "object")
                            message.effectiveState = new $util.LongBits(object.effectiveState.low >>> 0, object.effectiveState.high >>> 0).toNumber(true);
                    if (object.hostEnvironment != null)
                        if ($util.Long)
                            message.hostEnvironment = $util.Long.fromValue(object.hostEnvironment, true);
                        else if (typeof object.hostEnvironment === "string")
                            message.hostEnvironment = parseInt(object.hostEnvironment, 10);
                        else if (typeof object.hostEnvironment === "number")
                            message.hostEnvironment = object.hostEnvironment;
                        else if (typeof object.hostEnvironment === "object")
                            message.hostEnvironment = new $util.LongBits(object.hostEnvironment.low >>> 0, object.hostEnvironment.high >>> 0).toNumber(true);
                    if (object.cancel != null) {
                        if (!$util.isObject(object.cancel))
                            throw TypeError(".baml_bridge.cffi.v1.HostInvocation.cancel: object expected");
                        message.cancel = $root.baml_bridge.cffi.v1.BamlOutboundValue.fromObject(object.cancel, long + 1);
                    }
                    if (object.deadlineNs != null)
                        if ($util.Long)
                            message.deadlineNs = $util.Long.fromValue(object.deadlineNs, true);
                        else if (typeof object.deadlineNs === "string")
                            message.deadlineNs = parseInt(object.deadlineNs, 10);
                        else if (typeof object.deadlineNs === "number")
                            message.deadlineNs = object.deadlineNs;
                        else if (typeof object.deadlineNs === "object")
                            message.deadlineNs = new $util.LongBits(object.deadlineNs.low >>> 0, object.deadlineNs.high >>> 0).toNumber(true);
                    return message;
                };

                HostInvocation.toObject = function toObject(message, options, q) {
                    if (!options)
                        options = {};
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    let object = {};
                    if (options.defaults) {
                        if ($util.Long) {
                            let long = new $util.Long(0, 0, true);
                            object.hostValueKey = options.longs === String ? long.toString() : options.longs === Number ? long.toNumber() : typeof BigInt !== "undefined" && options.longs === BigInt ? long.toBigInt() : long;
                        } else
                            object.hostValueKey = options.longs === String ? "0" : typeof BigInt !== "undefined" && options.longs === BigInt ? BigInt("0") : 0;
                        object.callbackId = 0;
                        if (options.bytes === String)
                            object.applicationArgs = "";
                        else {
                            object.applicationArgs = [];
                            if (options.bytes !== Array)
                                object.applicationArgs = $util.newBuffer(object.applicationArgs);
                        }
                        if ($util.Long) {
                            let long = new $util.Long(0, 0, true);
                            object.effectiveState = options.longs === String ? long.toString() : options.longs === Number ? long.toNumber() : typeof BigInt !== "undefined" && options.longs === BigInt ? long.toBigInt() : long;
                        } else
                            object.effectiveState = options.longs === String ? "0" : typeof BigInt !== "undefined" && options.longs === BigInt ? BigInt("0") : 0;
                        if ($util.Long) {
                            let long = new $util.Long(0, 0, true);
                            object.hostEnvironment = options.longs === String ? long.toString() : options.longs === Number ? long.toNumber() : typeof BigInt !== "undefined" && options.longs === BigInt ? long.toBigInt() : long;
                        } else
                            object.hostEnvironment = options.longs === String ? "0" : typeof BigInt !== "undefined" && options.longs === BigInt ? BigInt("0") : 0;
                        object.cancel = null;
                    }
                    if (message.hostValueKey != null && message.hasOwnProperty("hostValueKey"))
                        if (typeof BigInt !== "undefined" && options.longs === BigInt)
                            object.hostValueKey = typeof message.hostValueKey === "number" ? BigInt(message.hostValueKey) : $util.Long.fromBits(message.hostValueKey.low >>> 0, message.hostValueKey.high >>> 0, true).toBigInt();
                        else if (typeof message.hostValueKey === "number")
                            object.hostValueKey = options.longs === String ? String(message.hostValueKey) : message.hostValueKey;
                        else
                            object.hostValueKey = options.longs === String ? $util.Long.prototype.toString.call(message.hostValueKey) : options.longs === Number ? new $util.LongBits(message.hostValueKey.low >>> 0, message.hostValueKey.high >>> 0).toNumber(true) : message.hostValueKey;
                    if (message.callbackId != null && message.hasOwnProperty("callbackId"))
                        object.callbackId = message.callbackId;
                    if (message.applicationArgs != null && message.hasOwnProperty("applicationArgs"))
                        object.applicationArgs = options.bytes === String ? $util.base64.encode(message.applicationArgs, 0, message.applicationArgs.length) : options.bytes === Array ? Array.prototype.slice.call(message.applicationArgs) : message.applicationArgs;
                    if (message.effectiveState != null && message.hasOwnProperty("effectiveState"))
                        if (typeof BigInt !== "undefined" && options.longs === BigInt)
                            object.effectiveState = typeof message.effectiveState === "number" ? BigInt(message.effectiveState) : $util.Long.fromBits(message.effectiveState.low >>> 0, message.effectiveState.high >>> 0, true).toBigInt();
                        else if (typeof message.effectiveState === "number")
                            object.effectiveState = options.longs === String ? String(message.effectiveState) : message.effectiveState;
                        else
                            object.effectiveState = options.longs === String ? $util.Long.prototype.toString.call(message.effectiveState) : options.longs === Number ? new $util.LongBits(message.effectiveState.low >>> 0, message.effectiveState.high >>> 0).toNumber(true) : message.effectiveState;
                    if (message.hostEnvironment != null && message.hasOwnProperty("hostEnvironment"))
                        if (typeof BigInt !== "undefined" && options.longs === BigInt)
                            object.hostEnvironment = typeof message.hostEnvironment === "number" ? BigInt(message.hostEnvironment) : $util.Long.fromBits(message.hostEnvironment.low >>> 0, message.hostEnvironment.high >>> 0, true).toBigInt();
                        else if (typeof message.hostEnvironment === "number")
                            object.hostEnvironment = options.longs === String ? String(message.hostEnvironment) : message.hostEnvironment;
                        else
                            object.hostEnvironment = options.longs === String ? $util.Long.prototype.toString.call(message.hostEnvironment) : options.longs === Number ? new $util.LongBits(message.hostEnvironment.low >>> 0, message.hostEnvironment.high >>> 0).toNumber(true) : message.hostEnvironment;
                    if (message.cancel != null && message.hasOwnProperty("cancel"))
                        object.cancel = $root.baml_bridge.cffi.v1.BamlOutboundValue.toObject(message.cancel, options, q + 1);
                    if (message.deadlineNs != null && message.hasOwnProperty("deadlineNs")) {
                        if (typeof BigInt !== "undefined" && options.longs === BigInt)
                            object.deadlineNs = typeof message.deadlineNs === "number" ? BigInt(message.deadlineNs) : $util.Long.fromBits(message.deadlineNs.low >>> 0, message.deadlineNs.high >>> 0, true).toBigInt();
                        else if (typeof message.deadlineNs === "number")
                            object.deadlineNs = options.longs === String ? String(message.deadlineNs) : message.deadlineNs;
                        else
                            object.deadlineNs = options.longs === String ? $util.Long.prototype.toString.call(message.deadlineNs) : options.longs === Number ? new $util.LongBits(message.deadlineNs.low >>> 0, message.deadlineNs.high >>> 0).toNumber(true) : message.deadlineNs;
                        if (options.oneofs)
                            object._deadlineNs = "deadlineNs";
                    }
                    return object;
                };

                HostInvocation.prototype.toJSON = function toJSON() {
                    return this.constructor.toObject(this, $protobuf.util.toJSONOptions);
                };

                HostInvocation.getTypeUrl = function getTypeUrl(typeUrlPrefix) {
                    if (typeUrlPrefix === undefined) {
                        typeUrlPrefix = "type.googleapis.com";
                    }
                    return typeUrlPrefix + "/baml_bridge.cffi.v1.HostInvocation";
                };

                return HostInvocation;
            })();

            v1.BamlToHostArg = (function() {

                function BamlToHostArg(properties) {
                    if (properties)
                        for (let keys = Object.keys(properties), i = 0; i < keys.length; ++i)
                            if (properties[keys[i]] != null && keys[i] !== "__proto__")
                                this[keys[i]] = properties[keys[i]];
                }

                BamlToHostArg.prototype.value = null;

                BamlToHostArg.prototype.argName = "";

                BamlToHostArg.prototype.isOptionalArg = false;

                BamlToHostArg.create = function create(properties) {
                    return new BamlToHostArg(properties);
                };

                BamlToHostArg.encode = function encode(message, writer, q) {
                    if (!writer)
                        writer = $Writer.create();
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    if (message.value != null && Object.hasOwnProperty.call(message, "value"))
                        $root.baml_bridge.cffi.v1.BamlOutboundValue.encode(message.value, writer.uint32(10).fork(), q + 1).ldelim();
                    if (message.argName != null && Object.hasOwnProperty.call(message, "argName"))
                        writer.uint32(18).string(message.argName);
                    if (message.isOptionalArg != null && Object.hasOwnProperty.call(message, "isOptionalArg"))
                        writer.uint32(24).bool(message.isOptionalArg);
                    return writer;
                };

                BamlToHostArg.encodeDelimited = function encodeDelimited(message, writer) {
                    return this.encode(message, writer && writer.len ? writer.fork() : writer).ldelim();
                };

                BamlToHostArg.decode = function decode(reader, length, error, long) {
                    if (!(reader instanceof $Reader))
                        reader = $Reader.create(reader);
                    if (long === undefined)
                        long = 0;
                    if (long > $Reader.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let end = length === undefined ? reader.len : reader.pos + length, message = new $root.baml_bridge.cffi.v1.BamlToHostArg();
                    while (reader.pos < end) {
                        let tag = reader.uint32();
                        if (tag === error)
                            break;
                        switch (tag >>> 3) {
                        case 1: {
                                message.value = $root.baml_bridge.cffi.v1.BamlOutboundValue.decode(reader, reader.uint32(), undefined, long + 1);
                                break;
                            }
                        case 2: {
                                message.argName = reader.string();
                                break;
                            }
                        case 3: {
                                message.isOptionalArg = reader.bool();
                                break;
                            }
                        default:
                            reader.skipType(tag & 7, long);
                            break;
                        }
                    }
                    return message;
                };

                BamlToHostArg.decodeDelimited = function decodeDelimited(reader) {
                    if (!(reader instanceof $Reader))
                        reader = new $Reader(reader);
                    return this.decode(reader, reader.uint32());
                };

                BamlToHostArg.verify = function verify(message, long) {
                    if (typeof message !== "object" || message === null)
                        return "object expected";
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        return "maximum nesting depth exceeded";
                    if (message.value != null && message.hasOwnProperty("value")) {
                        let error = $root.baml_bridge.cffi.v1.BamlOutboundValue.verify(message.value, long + 1);
                        if (error)
                            return "value." + error;
                    }
                    if (message.argName != null && message.hasOwnProperty("argName"))
                        if (!$util.isString(message.argName))
                            return "argName: string expected";
                    if (message.isOptionalArg != null && message.hasOwnProperty("isOptionalArg"))
                        if (typeof message.isOptionalArg !== "boolean")
                            return "isOptionalArg: boolean expected";
                    return null;
                };

                BamlToHostArg.fromObject = function fromObject(object, long) {
                    if (object instanceof $root.baml_bridge.cffi.v1.BamlToHostArg)
                        return object;
                    if (!$util.isObject(object))
                        throw TypeError(".baml_bridge.cffi.v1.BamlToHostArg: object expected");
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let message = new $root.baml_bridge.cffi.v1.BamlToHostArg();
                    if (object.value != null) {
                        if (!$util.isObject(object.value))
                            throw TypeError(".baml_bridge.cffi.v1.BamlToHostArg.value: object expected");
                        message.value = $root.baml_bridge.cffi.v1.BamlOutboundValue.fromObject(object.value, long + 1);
                    }
                    if (object.argName != null)
                        message.argName = String(object.argName);
                    if (object.isOptionalArg != null)
                        message.isOptionalArg = Boolean(object.isOptionalArg);
                    return message;
                };

                BamlToHostArg.toObject = function toObject(message, options, q) {
                    if (!options)
                        options = {};
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    let object = {};
                    if (options.defaults) {
                        object.value = null;
                        object.argName = "";
                        object.isOptionalArg = false;
                    }
                    if (message.value != null && message.hasOwnProperty("value"))
                        object.value = $root.baml_bridge.cffi.v1.BamlOutboundValue.toObject(message.value, options, q + 1);
                    if (message.argName != null && message.hasOwnProperty("argName"))
                        object.argName = message.argName;
                    if (message.isOptionalArg != null && message.hasOwnProperty("isOptionalArg"))
                        object.isOptionalArg = message.isOptionalArg;
                    return object;
                };

                BamlToHostArg.prototype.toJSON = function toJSON() {
                    return this.constructor.toObject(this, $protobuf.util.toJSONOptions);
                };

                BamlToHostArg.getTypeUrl = function getTypeUrl(typeUrlPrefix) {
                    if (typeUrlPrefix === undefined) {
                        typeUrlPrefix = "type.googleapis.com";
                    }
                    return typeUrlPrefix + "/baml_bridge.cffi.v1.BamlToHostArg";
                };

                return BamlToHostArg;
            })();

            v1.BamlLiteralValue = (function() {

                function BamlLiteralValue(properties) {
                    if (properties)
                        for (let keys = Object.keys(properties), i = 0; i < keys.length; ++i)
                            if (properties[keys[i]] != null && keys[i] !== "__proto__")
                                this[keys[i]] = properties[keys[i]];
                }

                BamlLiteralValue.prototype.stringValue = null;

                BamlLiteralValue.prototype.intValue = null;

                BamlLiteralValue.prototype.boolValue = null;

                BamlLiteralValue.prototype.bigintValue = null;

                BamlLiteralValue.prototype.floatValue = null;

                let $oneOfFields;

                Object.defineProperty(BamlLiteralValue.prototype, "literal", {
                    get: $util.oneOfGetter($oneOfFields = ["stringValue", "intValue", "boolValue", "bigintValue", "floatValue"]),
                    set: $util.oneOfSetter($oneOfFields)
                });

                BamlLiteralValue.create = function create(properties) {
                    return new BamlLiteralValue(properties);
                };

                BamlLiteralValue.encode = function encode(message, writer, q) {
                    if (!writer)
                        writer = $Writer.create();
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    if (message.stringValue != null && Object.hasOwnProperty.call(message, "stringValue"))
                        writer.uint32(10).string(message.stringValue);
                    if (message.intValue != null && Object.hasOwnProperty.call(message, "intValue"))
                        writer.uint32(16).int64(message.intValue);
                    if (message.boolValue != null && Object.hasOwnProperty.call(message, "boolValue"))
                        writer.uint32(24).bool(message.boolValue);
                    if (message.bigintValue != null && Object.hasOwnProperty.call(message, "bigintValue"))
                        writer.uint32(34).string(message.bigintValue);
                    if (message.floatValue != null && Object.hasOwnProperty.call(message, "floatValue"))
                        writer.uint32(42).string(message.floatValue);
                    return writer;
                };

                BamlLiteralValue.encodeDelimited = function encodeDelimited(message, writer) {
                    return this.encode(message, writer && writer.len ? writer.fork() : writer).ldelim();
                };

                BamlLiteralValue.decode = function decode(reader, length, error, long) {
                    if (!(reader instanceof $Reader))
                        reader = $Reader.create(reader);
                    if (long === undefined)
                        long = 0;
                    if (long > $Reader.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let end = length === undefined ? reader.len : reader.pos + length, message = new $root.baml_bridge.cffi.v1.BamlLiteralValue();
                    while (reader.pos < end) {
                        let tag = reader.uint32();
                        if (tag === error)
                            break;
                        switch (tag >>> 3) {
                        case 1: {
                                message.stringValue = reader.string();
                                break;
                            }
                        case 2: {
                                message.intValue = reader.int64();
                                break;
                            }
                        case 3: {
                                message.boolValue = reader.bool();
                                break;
                            }
                        case 4: {
                                message.bigintValue = reader.string();
                                break;
                            }
                        case 5: {
                                message.floatValue = reader.string();
                                break;
                            }
                        default:
                            reader.skipType(tag & 7, long);
                            break;
                        }
                    }
                    return message;
                };

                BamlLiteralValue.decodeDelimited = function decodeDelimited(reader) {
                    if (!(reader instanceof $Reader))
                        reader = new $Reader(reader);
                    return this.decode(reader, reader.uint32());
                };

                BamlLiteralValue.verify = function verify(message, long) {
                    if (typeof message !== "object" || message === null)
                        return "object expected";
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        return "maximum nesting depth exceeded";
                    let properties = {};
                    if (message.stringValue != null && message.hasOwnProperty("stringValue")) {
                        properties.literal = 1;
                        if (!$util.isString(message.stringValue))
                            return "stringValue: string expected";
                    }
                    if (message.intValue != null && message.hasOwnProperty("intValue")) {
                        if (properties.literal === 1)
                            return "literal: multiple values";
                        properties.literal = 1;
                        if (!$util.isInteger(message.intValue) && !(message.intValue && $util.isInteger(message.intValue.low) && $util.isInteger(message.intValue.high)))
                            return "intValue: integer|Long expected";
                    }
                    if (message.boolValue != null && message.hasOwnProperty("boolValue")) {
                        if (properties.literal === 1)
                            return "literal: multiple values";
                        properties.literal = 1;
                        if (typeof message.boolValue !== "boolean")
                            return "boolValue: boolean expected";
                    }
                    if (message.bigintValue != null && message.hasOwnProperty("bigintValue")) {
                        if (properties.literal === 1)
                            return "literal: multiple values";
                        properties.literal = 1;
                        if (!$util.isString(message.bigintValue))
                            return "bigintValue: string expected";
                    }
                    if (message.floatValue != null && message.hasOwnProperty("floatValue")) {
                        if (properties.literal === 1)
                            return "literal: multiple values";
                        properties.literal = 1;
                        if (!$util.isString(message.floatValue))
                            return "floatValue: string expected";
                    }
                    return null;
                };

                BamlLiteralValue.fromObject = function fromObject(object, long) {
                    if (object instanceof $root.baml_bridge.cffi.v1.BamlLiteralValue)
                        return object;
                    if (!$util.isObject(object))
                        throw TypeError(".baml_bridge.cffi.v1.BamlLiteralValue: object expected");
                    if (long === undefined)
                        long = 0;
                    if (long > $util.recursionLimit)
                        throw Error("maximum nesting depth exceeded");
                    let message = new $root.baml_bridge.cffi.v1.BamlLiteralValue();
                    if (object.stringValue != null)
                        message.stringValue = String(object.stringValue);
                    if (object.intValue != null)
                        if ($util.Long)
                            message.intValue = $util.Long.fromValue(object.intValue, false);
                        else if (typeof object.intValue === "string")
                            message.intValue = parseInt(object.intValue, 10);
                        else if (typeof object.intValue === "number")
                            message.intValue = object.intValue;
                        else if (typeof object.intValue === "object")
                            message.intValue = new $util.LongBits(object.intValue.low >>> 0, object.intValue.high >>> 0).toNumber();
                    if (object.boolValue != null)
                        message.boolValue = Boolean(object.boolValue);
                    if (object.bigintValue != null)
                        message.bigintValue = String(object.bigintValue);
                    if (object.floatValue != null)
                        message.floatValue = String(object.floatValue);
                    return message;
                };

                BamlLiteralValue.toObject = function toObject(message, options, q) {
                    if (!options)
                        options = {};
                    if (q === undefined)
                        q = 0;
                    if (q > $util.recursionLimit)
                        throw Error("max depth exceeded");
                    let object = {};
                    if (message.stringValue != null && message.hasOwnProperty("stringValue")) {
                        object.stringValue = message.stringValue;
                        if (options.oneofs)
                            object.literal = "stringValue";
                    }
                    if (message.intValue != null && message.hasOwnProperty("intValue")) {
                        if (typeof BigInt !== "undefined" && options.longs === BigInt)
                            object.intValue = typeof message.intValue === "number" ? BigInt(message.intValue) : $util.Long.fromBits(message.intValue.low >>> 0, message.intValue.high >>> 0, false).toBigInt();
                        else if (typeof message.intValue === "number")
                            object.intValue = options.longs === String ? String(message.intValue) : message.intValue;
                        else
                            object.intValue = options.longs === String ? $util.Long.prototype.toString.call(message.intValue) : options.longs === Number ? new $util.LongBits(message.intValue.low >>> 0, message.intValue.high >>> 0).toNumber() : message.intValue;
                        if (options.oneofs)
                            object.literal = "intValue";
                    }
                    if (message.boolValue != null && message.hasOwnProperty("boolValue")) {
                        object.boolValue = message.boolValue;
                        if (options.oneofs)
                            object.literal = "boolValue";
                    }
                    if (message.bigintValue != null && message.hasOwnProperty("bigintValue")) {
                        object.bigintValue = message.bigintValue;
                        if (options.oneofs)
                            object.literal = "bigintValue";
                    }
                    if (message.floatValue != null && message.hasOwnProperty("floatValue")) {
                        object.floatValue = message.floatValue;
                        if (options.oneofs)
                            object.literal = "floatValue";
                    }
                    return object;
                };

                BamlLiteralValue.prototype.toJSON = function toJSON() {
                    return this.constructor.toObject(this, $protobuf.util.toJSONOptions);
                };

                BamlLiteralValue.getTypeUrl = function getTypeUrl(typeUrlPrefix) {
                    if (typeUrlPrefix === undefined) {
                        typeUrlPrefix = "type.googleapis.com";
                    }
                    return typeUrlPrefix + "/baml_bridge.cffi.v1.BamlLiteralValue";
                };

                return BamlLiteralValue;
            })();

            return v1;
        })();

        return cffi;
    })();

    return baml_bridge;
})();

export { $root as default };
