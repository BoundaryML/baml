# -*- coding: utf-8 -*-
from google.protobuf import descriptor as _descriptor
from google.protobuf import descriptor_pool as _descriptor_pool
from google.protobuf import runtime_version as _runtime_version
from google.protobuf import symbol_database as _symbol_database
from google.protobuf.internal import builder as _builder
_runtime_version.ValidateProtobufRuntimeVersion(
    _runtime_version.Domain.PUBLIC,
    6,
    31,
    1,
    '',
    'baml_bridge/cffi/v1/baml_type.proto'
)

_sym_db = _symbol_database.Default()




DESCRIPTOR = _descriptor_pool.Default().AddSerializedFile(b'\n#baml_bridge/cffi/v1/baml_type.proto\x12\x13\x62\x61ml_bridge.cffi.v1\"\x87\n\n\x06\x42\x61mlTy\x12\x39\n\tprimitive\x18\x01 \x01(\x0b\x32$.baml_bridge.cffi.v1.BamlTyPrimitiveH\x00\x12\x34\n\x08\x63lass_ty\x18\x02 \x01(\x0b\x32 .baml_bridge.cffi.v1.BamlTyClassH\x00\x12/\n\x04\x65num\x18\x03 \x01(\x0b\x32\x1f.baml_bridge.cffi.v1.BamlTyEnumH\x00\x12/\n\x04list\x18\x04 \x01(\x0b\x32\x1f.baml_bridge.cffi.v1.BamlTyListH\x00\x12-\n\x03map\x18\x05 \x01(\x0b\x32\x1e.baml_bridge.cffi.v1.BamlTyMapH\x00\x12\x37\n\x08optional\x18\x06 \x01(\x0b\x32#.baml_bridge.cffi.v1.BamlTyOptionalH\x00\x12\x31\n\x05union\x18\x07 \x01(\x0b\x32 .baml_bridge.cffi.v1.BamlTyUnionH\x00\x12\x35\n\x07literal\x18\x08 \x01(\x0b\x32\".baml_bridge.cffi.v1.BamlTyLiteralH\x00\x12:\n\ntype_alias\x18\t \x01(\x0b\x32$.baml_bridge.cffi.v1.BamlTyTypeAliasH\x00\x12\x35\n\x07unknown\x18\n \x01(\x0b\x32\".baml_bridge.cffi.v1.BamlTyUnknownH\x00\x12\x31\n\x05media\x18\x0b \x01(\x0b\x32 .baml_bridge.cffi.v1.BamlTyMediaH\x00\x12\x39\n\tinterface\x18\x0c \x01(\x0b\x32$.baml_bridge.cffi.v1.BamlTyInterfaceH\x00\x12>\n\x0c\x65num_variant\x18\r \x01(\x0b\x32&.baml_bridge.cffi.v1.BamlTyEnumVariantH\x00\x12\x37\n\x08\x66unction\x18\x0e \x01(\x0b\x32#.baml_bridge.cffi.v1.BamlTyFunctionH\x00\x12\x33\n\x06\x66uture\x18\x0f \x01(\x0b\x32!.baml_bridge.cffi.v1.BamlTyFutureH\x00\x12\x38\n\tmeta_type\x18\x11 \x01(\x0b\x32#.baml_bridge.cffi.v1.BamlTyMetaTypeH\x00\x12\x37\n\x08resource\x18\x12 \x01(\x0b\x32#.baml_bridge.cffi.v1.BamlTyResourceH\x00\x12:\n\nprompt_ast\x18\x13 \x01(\x0b\x32$.baml_bridge.cffi.v1.BamlTyPromptAstH\x00\x12\x36\n\x08type_var\x18\x16 \x01(\x0b\x32\".baml_bridge.cffi.v1.BamlTyTypeVarH\x00\x12Y\n\x1a\x61ssociated_type_projection\x18\x17 \x01(\x0b\x32\x33.baml_bridge.cffi.v1.BamlTyAssociatedTypeProjectionH\x00\x12\x31\n\x05never\x18\x18 \x01(\x0b\x32 .baml_bridge.cffi.v1.BamlTyNeverH\x00\x12\x31\n\x05tuple\x18\x19 \x01(\x0b\x32 .baml_bridge.cffi.v1.BamlTyTupleH\x00\x42\x04\n\x02tyJ\x04\x08\x14\x10\x15J\x04\x08\x10\x10\x11R\x04voidR\trust_type\"I\n\x0f\x42\x61mlTyPrimitive\x12\x36\n\x04kind\x18\x01 \x01(\x0e\x32(.baml_bridge.cffi.v1.BamlTyPrimitiveKind\"\x80\x01\n\x0b\x42\x61mlTyClass\x12\x0e\n\x04name\x18\x01 \x01(\tH\x00\x12\x0e\n\x04live\x18\x03 \x01(\x04H\x00\x12\x19\n\x0f\x61nonymous_label\x18\x04 \x01(\tH\x00\x12.\n\ttype_args\x18\x02 \x03(\x0b\x32\x1b.baml_bridge.cffi.v1.BamlTyB\x06\n\x04head\"\x84\x01\n\x0f\x42\x61mlTyTypeAlias\x12\x0e\n\x04name\x18\x01 \x01(\tH\x00\x12\x0e\n\x04live\x18\x03 \x01(\x04H\x00\x12\x19\n\x0f\x61nonymous_label\x18\x04 \x01(\tH\x00\x12.\n\ttype_args\x18\x02 \x03(\x0b\x32\x1b.baml_bridge.cffi.v1.BamlTyB\x06\n\x04head\"O\n\nBamlTyEnum\x12\x0e\n\x04name\x18\x01 \x01(\tH\x00\x12\x0e\n\x04live\x18\x02 \x01(\x04H\x00\x12\x19\n\x0f\x61nonymous_label\x18\x03 \x01(\tH\x00\x42\x06\n\x04head\"7\n\nBamlTyList\x12)\n\x04item\x18\x01 \x01(\x0b\x32\x1b.baml_bridge.cffi.v1.BamlTy\"a\n\tBamlTyMap\x12(\n\x03key\x18\x01 \x01(\x0b\x32\x1b.baml_bridge.cffi.v1.BamlTy\x12*\n\x05value\x18\x02 \x01(\x0b\x32\x1b.baml_bridge.cffi.v1.BamlTy\"<\n\x0e\x42\x61mlTyOptional\x12*\n\x05inner\x18\x01 \x01(\x0b\x32\x1b.baml_bridge.cffi.v1.BamlTy\";\n\x0b\x42\x61mlTyUnion\x12,\n\x07options\x18\x01 \x03(\x0b\x32\x1b.baml_bridge.cffi.v1.BamlTy\"9\n\x0b\x42\x61mlTyTuple\x12*\n\x05items\x18\x01 \x03(\x0b\x32\x1b.baml_bridge.cffi.v1.BamlTy\"\x0f\n\rBamlTyUnknown\"\x8c\x01\n\rBamlTyLiteral\x12\x16\n\x0cstring_value\x18\x01 \x01(\tH\x00\x12\x13\n\tint_value\x18\x02 \x01(\x03H\x00\x12\x14\n\nbool_value\x18\x03 \x01(\x08H\x00\x12\x16\n\x0c\x62igint_value\x18\x04 \x01(\tH\x00\x12\x15\n\x0b\x66loat_value\x18\x05 \x01(\tH\x00\x42\t\n\x07literal\"A\n\x0b\x42\x61mlTyMedia\x12\x32\n\x04kind\x18\x01 \x01(\x0e\x32$.baml_bridge.cffi.v1.BamlTyMediaKind\"\xc4\x01\n\x0f\x42\x61mlTyInterface\x12\x0e\n\x04name\x18\x01 \x01(\tH\x00\x12\x0e\n\x04live\x18\x04 \x01(\x04H\x00\x12\x19\n\x0f\x61nonymous_label\x18\x05 \x01(\tH\x00\x12.\n\ttype_args\x18\x02 \x03(\x0b\x32\x1b.baml_bridge.cffi.v1.BamlTy\x12>\n\x08\x62indings\x18\x03 \x03(\x0b\x32,.baml_bridge.cffi.v1.BamlTyAssociatedBindingB\x06\n\x04head\"P\n\x17\x42\x61mlTyAssociatedBinding\x12\x0c\n\x04name\x18\x01 \x01(\t\x12\'\n\x02ty\x18\x02 \x01(\x0b\x32\x1b.baml_bridge.cffi.v1.BamlTy\"g\n\x11\x42\x61mlTyEnumVariant\x12\x0e\n\x04name\x18\x01 \x01(\tH\x00\x12\x0e\n\x04live\x18\x03 \x01(\x04H\x00\x12\x19\n\x0f\x61nonymous_label\x18\x04 \x01(\tH\x00\x12\x0f\n\x07variant\x18\x02 \x01(\tB\x06\n\x04head\"\x96\x01\n\x13\x42\x61mlTyFunctionParam\x12\x11\n\x04name\x18\x01 \x01(\tH\x00\x88\x01\x01\x12\'\n\x02ty\x18\x02 \x01(\x0b\x32\x1b.baml_bridge.cffi.v1.BamlTy\x12:\n\x04mode\x18\x03 \x01(\x0e\x32,.baml_bridge.cffi.v1.BamlTyFunctionParamModeB\x07\n\x05_name\"\xbf\x01\n\x0e\x42\x61mlTyFunction\x12\x16\n\x0egeneric_params\x18\x01 \x03(\t\x12\x38\n\x06params\x18\x03 \x03(\x0b\x32(.baml_bridge.cffi.v1.BamlTyFunctionParam\x12(\n\x03ret\x18\x04 \x01(\x0b\x32\x1b.baml_bridge.cffi.v1.BamlTy\x12+\n\x06throws\x18\x05 \x01(\x0b\x32\x1b.baml_bridge.cffi.v1.BamlTyJ\x04\x08\x02\x10\x03\"f\n\x0c\x42\x61mlTyFuture\x12*\n\x05value\x18\x01 \x01(\x0b\x32\x1b.baml_bridge.cffi.v1.BamlTy\x12*\n\x05\x65rror\x18\x02 \x01(\x0b\x32\x1b.baml_bridge.cffi.v1.BamlTy\"\x10\n\x0e\x42\x61mlTyMetaType\"\x10\n\x0e\x42\x61mlTyResource\"\x11\n\x0f\x42\x61mlTyPromptAst\",\n\rBamlTyTypeVar\x12\x0c\n\x04name\x18\x01 \x01(\t\x12\r\n\x05index\x18\x02 \x01(\r\"\x8b\x01\n\x1e\x42\x61mlTyAssociatedTypeProjection\x12)\n\x04\x62\x61se\x18\x01 \x01(\x0b\x32\x1b.baml_bridge.cffi.v1.BamlTy\x12.\n\tinterface\x18\x02 \x01(\x0b\x32\x1b.baml_bridge.cffi.v1.BamlTy\x12\x0e\n\x06member\x18\x03 \x01(\t\"\r\n\x0b\x42\x61mlTyNever*\x81\x02\n\x13\x42\x61mlTyPrimitiveKind\x12!\n\x1d\x42\x41ML_TY_PRIMITIVE_UNSPECIFIED\x10\x00\x12\x1c\n\x18\x42\x41ML_TY_PRIMITIVE_STRING\x10\x01\x12\x19\n\x15\x42\x41ML_TY_PRIMITIVE_INT\x10\x02\x12\x1b\n\x17\x42\x41ML_TY_PRIMITIVE_FLOAT\x10\x03\x12\x1a\n\x16\x42\x41ML_TY_PRIMITIVE_BOOL\x10\x04\x12\x1a\n\x16\x42\x41ML_TY_PRIMITIVE_NULL\x10\x05\x12\x1b\n\x17\x42\x41ML_TY_PRIMITIVE_BYTES\x10\x06\x12\x1c\n\x18\x42\x41ML_TY_PRIMITIVE_BIGINT\x10\x07*\xcb\x01\n\x0f\x42\x61mlTyMediaKind\x12\"\n\x1e\x42\x41ML_TY_MEDIA_KIND_UNSPECIFIED\x10\x00\x12\x1c\n\x18\x42\x41ML_TY_MEDIA_KIND_IMAGE\x10\x01\x12\x1c\n\x18\x42\x41ML_TY_MEDIA_KIND_AUDIO\x10\x02\x12\x1c\n\x18\x42\x41ML_TY_MEDIA_KIND_VIDEO\x10\x03\x12\x1a\n\x16\x42\x41ML_TY_MEDIA_KIND_PDF\x10\x04\x12\x1e\n\x1a\x42\x41ML_TY_MEDIA_KIND_GENERIC\x10\x05*\x9a\x01\n\x17\x42\x61mlTyFunctionParamMode\x12+\n\'BAML_TY_FUNCTION_PARAM_MODE_UNSPECIFIED\x10\x00\x12(\n$BAML_TY_FUNCTION_PARAM_MODE_REQUIRED\x10\x01\x12(\n$BAML_TY_FUNCTION_PARAM_MODE_OPTIONAL\x10\x02\x42\nH\x03Z\x06./cffib\x06proto3')

_globals = globals()
_builder.BuildMessageAndEnumDescriptors(DESCRIPTOR, _globals)
_builder.BuildTopDescriptorsAndMessages(DESCRIPTOR, 'baml_bridge.cffi.v1.baml_type_pb2', _globals)
if not _descriptor._USE_C_DESCRIPTORS:
  _globals['DESCRIPTOR']._loaded_options = None
  _globals['DESCRIPTOR']._serialized_options = b'H\003Z\006./cffi'
  _globals['_BAMLTYPRIMITIVEKIND']._serialized_start=3433
  _globals['_BAMLTYPRIMITIVEKIND']._serialized_end=3690
  _globals['_BAMLTYMEDIAKIND']._serialized_start=3693
  _globals['_BAMLTYMEDIAKIND']._serialized_end=3896
  _globals['_BAMLTYFUNCTIONPARAMMODE']._serialized_start=3899
  _globals['_BAMLTYFUNCTIONPARAMMODE']._serialized_end=4053
  _globals['_BAMLTY']._serialized_start=61
  _globals['_BAMLTY']._serialized_end=1348
  _globals['_BAMLTYPRIMITIVE']._serialized_start=1350
  _globals['_BAMLTYPRIMITIVE']._serialized_end=1423
  _globals['_BAMLTYCLASS']._serialized_start=1426
  _globals['_BAMLTYCLASS']._serialized_end=1554
  _globals['_BAMLTYTYPEALIAS']._serialized_start=1557
  _globals['_BAMLTYTYPEALIAS']._serialized_end=1689
  _globals['_BAMLTYENUM']._serialized_start=1691
  _globals['_BAMLTYENUM']._serialized_end=1770
  _globals['_BAMLTYLIST']._serialized_start=1772
  _globals['_BAMLTYLIST']._serialized_end=1827
  _globals['_BAMLTYMAP']._serialized_start=1829
  _globals['_BAMLTYMAP']._serialized_end=1926
  _globals['_BAMLTYOPTIONAL']._serialized_start=1928
  _globals['_BAMLTYOPTIONAL']._serialized_end=1988
  _globals['_BAMLTYUNION']._serialized_start=1990
  _globals['_BAMLTYUNION']._serialized_end=2049
  _globals['_BAMLTYTUPLE']._serialized_start=2051
  _globals['_BAMLTYTUPLE']._serialized_end=2108
  _globals['_BAMLTYUNKNOWN']._serialized_start=2110
  _globals['_BAMLTYUNKNOWN']._serialized_end=2125
  _globals['_BAMLTYLITERAL']._serialized_start=2128
  _globals['_BAMLTYLITERAL']._serialized_end=2268
  _globals['_BAMLTYMEDIA']._serialized_start=2270
  _globals['_BAMLTYMEDIA']._serialized_end=2335
  _globals['_BAMLTYINTERFACE']._serialized_start=2338
  _globals['_BAMLTYINTERFACE']._serialized_end=2534
  _globals['_BAMLTYASSOCIATEDBINDING']._serialized_start=2536
  _globals['_BAMLTYASSOCIATEDBINDING']._serialized_end=2616
  _globals['_BAMLTYENUMVARIANT']._serialized_start=2618
  _globals['_BAMLTYENUMVARIANT']._serialized_end=2721
  _globals['_BAMLTYFUNCTIONPARAM']._serialized_start=2724
  _globals['_BAMLTYFUNCTIONPARAM']._serialized_end=2874
  _globals['_BAMLTYFUNCTION']._serialized_start=2877
  _globals['_BAMLTYFUNCTION']._serialized_end=3068
  _globals['_BAMLTYFUTURE']._serialized_start=3070
  _globals['_BAMLTYFUTURE']._serialized_end=3172
  _globals['_BAMLTYMETATYPE']._serialized_start=3174
  _globals['_BAMLTYMETATYPE']._serialized_end=3190
  _globals['_BAMLTYRESOURCE']._serialized_start=3192
  _globals['_BAMLTYRESOURCE']._serialized_end=3208
  _globals['_BAMLTYPROMPTAST']._serialized_start=3210
  _globals['_BAMLTYPROMPTAST']._serialized_end=3227
  _globals['_BAMLTYTYPEVAR']._serialized_start=3229
  _globals['_BAMLTYTYPEVAR']._serialized_end=3273
  _globals['_BAMLTYASSOCIATEDTYPEPROJECTION']._serialized_start=3276
  _globals['_BAMLTYASSOCIATEDTYPEPROJECTION']._serialized_end=3415
  _globals['_BAMLTYNEVER']._serialized_start=3417
  _globals['_BAMLTYNEVER']._serialized_end=3430
