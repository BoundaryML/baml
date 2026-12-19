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
    'baml_bridge/cffi/v1/baml_inbound.proto'
)

_sym_db = _symbol_database.Default()


from baml_bridge.cffi.v1 import baml_handle_pb2 as baml__bridge_dot_cffi_dot_v1_dot_baml__handle__pb2
from baml_bridge.cffi.v1 import baml_type_pb2 as baml__bridge_dot_cffi_dot_v1_dot_baml__type__pb2
from baml_bridge.cffi.v1 import baml_outbound_pb2 as baml__bridge_dot_cffi_dot_v1_dot_baml__outbound__pb2


DESCRIPTOR = _descriptor_pool.Default().AddSerializedFile(b'\n&baml_bridge/cffi/v1/baml_inbound.proto\x12\x13\x62\x61ml_bridge.cffi.v1\x1a%baml_bridge/cffi/v1/baml_handle.proto\x1a#baml_bridge/cffi/v1/baml_type.proto\x1a\'baml_bridge/cffi/v1/baml_outbound.proto\"\xde\x05\n\x0cInboundValue\x12/\n\nvalue_type\x18\x01 \x01(\x0b\x32\x1b.baml_bridge.cffi.v1.BamlTy\x12\x16\n\x0cstring_value\x18\x02 \x01(\tH\x00\x12\x13\n\tint_value\x18\x03 \x01(\x03H\x00\x12\x15\n\x0b\x66loat_value\x18\x04 \x01(\x01H\x00\x12\x14\n\nbool_value\x18\x05 \x01(\x08H\x00\x12;\n\nlist_value\x18\x06 \x01(\x0b\x32%.baml_bridge.cffi.v1.InboundListValueH\x00\x12\x39\n\tmap_value\x18\x07 \x01(\x0b\x32$.baml_bridge.cffi.v1.InboundMapValueH\x00\x12=\n\x0b\x63lass_value\x18\x08 \x01(\x0b\x32&.baml_bridge.cffi.v1.InboundClassValueH\x00\x12;\n\nenum_value\x18\t \x01(\x0b\x32%.baml_bridge.cffi.v1.InboundEnumValueH\x00\x12\x31\n\x06handle\x18\n \x01(\x0b\x32\x1f.baml_bridge.cffi.v1.BamlHandleH\x00\x12\x1a\n\x10uint8array_value\x18\x0b \x01(\x0cH\x00\x12\x16\n\x0c\x62igint_value\x18\x0c \x01(\tH\x00\x12/\n\x08ty_value\x18\r \x01(\x0b\x32\x1b.baml_bridge.cffi.v1.BamlTyH\x00\x12:\n\x0bmedia_value\x18\x0f \x01(\x0b\x32#.baml_bridge.cffi.v1.BamlValueMediaH\x00\x12\x43\n\x10prompt_ast_value\x18\x10 \x01(\x0b\x32\'.baml_bridge.cffi.v1.BamlValuePromptAstH\x00\x12\x19\n\x0fjs_number_value\x18\x11 \x01(\x01H\x00\x42\x07\n\x05valueJ\x04\x08\x0e\x10\x0fR\x0cty_def_value\"E\n\x10InboundListValue\x12\x31\n\x06values\x18\x01 \x03(\x0b\x32!.baml_bridge.cffi.v1.InboundValue\"H\n\x0fInboundMapValue\x12\x35\n\x07\x65ntries\x18\x01 \x03(\x0b\x32$.baml_bridge.cffi.v1.InboundMapEntry\"\xc2\x01\n\x0fInboundMapEntry\x12\x14\n\nstring_key\x18\x01 \x01(\tH\x00\x12\x11\n\x07int_key\x18\x02 \x01(\x03H\x00\x12\x12\n\x08\x62ool_key\x18\x03 \x01(\x08H\x00\x12\x39\n\x08\x65num_key\x18\x05 \x01(\x0b\x32%.baml_bridge.cffi.v1.InboundEnumValueH\x00\x12\x30\n\x05value\x18\x06 \x01(\x0b\x32!.baml_bridge.cffi.v1.InboundValueB\x05\n\x03key\"O\n\x11InboundClassValue\x12\x34\n\x06\x66ields\x18\x02 \x03(\x0b\x32$.baml_bridge.cffi.v1.InboundMapEntryJ\x04\x08\x01\x10\x02\"/\n\x10InboundEnumValue\x12\x0c\n\x04name\x18\x01 \x01(\t\x12\r\n\x05value\x18\x02 \x01(\t\"e\n\tBamlTyArg\x12\x10\n\x08type_var\x18\x01 \x01(\t\x12/\n\ntype_value\x18\x02 \x01(\x0b\x32\x1b.baml_bridge.cffi.v1.BamlTyJ\x04\x08\x03\x10\x04R\x0ftype_definition\"\x8b\x02\n\x10\x43\x61llFunctionArgs\x12\x34\n\x06kwargs\x18\x01 \x03(\x0b\x32$.baml_bridge.cffi.v1.InboundMapEntry\x12\x0f\n\x07\x63\x61ll_id\x18\x02 \x01(\x04\x12\x31\n\ttype_args\x18\x03 \x03(\x0b\x32\x1e.baml_bridge.cffi.v1.BamlTyArg\x12\x17\n\rfunction_name\x18\x04 \x01(\tH\x00\x12\x19\n\x0f\x66unction_handle\x18\x05 \x01(\x04H\x00\x12:\n\ninvocation\x18\x06 \x01(\x0b\x32&.baml_bridge.cffi.v1.InvocationOptionsB\r\n\x0b\x63\x61ll_target\"\xd7\x01\n\x11InvocationOptions\x12\x32\n\x05trace\x18\x01 \x01(\x0b\x32#.baml_bridge.cffi.v1.TraceSelection\x12\x31\n\x06\x63\x61ncel\x18\x02 \x01(\x0b\x32!.baml_bridge.cffi.v1.InboundValue\x12\x18\n\x0b\x64\x65\x61\x64line_ns\x18\x03 \x01(\x04H\x00\x88\x01\x01\x12\x17\n\x0finherited_state\x18\x04 \x01(\x04\x12\x18\n\x10host_environment\x18\x05 \x01(\x04\x42\x0e\n\x0c_deadline_ns\"j\n\x0eTraceSelection\x12\x34\n\x07options\x18\x01 \x01(\x0b\x32!.baml_bridge.cffi.v1.TraceOptionsH\x00\x12\x15\n\x0breservation\x18\x02 \x01(\x04H\x00\x42\x0b\n\tselection\"\xef\x02\n\x0cTraceOptions\x12\x31\n\x04mode\x18\x01 \x01(\x0e\x32\x1e.baml_bridge.cffi.v1.TraceModeH\x00\x88\x01\x01\x12\x13\n\x06inputs\x18\x02 \x01(\x08H\x01\x88\x01\x01\x12\x13\n\x06output\x18\x03 \x01(\x08H\x02\x88\x01\x01\x12\x12\n\x05\x65rror\x18\x04 \x01(\x08H\x03\x88\x01\x01\x12\x18\n\x0b\x64istinct_id\x18\x05 \x01(\tH\x04\x88\x01\x01\x12\x41\n\x08metadata\x18\x06 \x03(\x0b\x32/.baml_bridge.cffi.v1.TraceOptions.MetadataEntry\x1aX\n\rMetadataEntry\x12\x0b\n\x03key\x18\x01 \x01(\t\x12\x36\n\x05value\x18\x02 \x01(\x0b\x32\'.baml_bridge.cffi.v1.TraceMetadataValue:\x02\x38\x01\x42\x07\n\x05_modeB\t\n\x07_inputsB\t\n\x07_outputB\x08\n\x06_errorB\x0e\n\x0c_distinct_id\"\x89\x01\n\x12TraceMetadataValue\x12\x16\n\x0cstring_value\x18\x01 \x01(\tH\x00\x12\x13\n\tint_value\x18\x02 \x01(\x12H\x00\x12\x15\n\x0b\x66loat_value\x18\x03 \x01(\x01H\x00\x12\x14\n\nbool_value\x18\x04 \x01(\x08H\x00\x12\x10\n\x06remove\x18\x05 \x01(\x08H\x00\x42\x07\n\x05value\"&\n\x07\x43\x61llAck\x12\x0f\n\x05\x65rror\x18\x01 \x01(\tH\x00\x42\n\n\x08response\"\xf9\x01\n\x12HostCallCompletion\x12\x35\n\x08returned\x18\x01 \x01(\x0b\x32!.baml_bridge.cffi.v1.InboundValueH\x00\x12\x33\n\x06thrown\x18\x02 \x01(\x0b\x32!.baml_bridge.cffi.v1.InboundValueH\x00\x12\x34\n\x06raised\x18\x03 \x01(\x0b\x32\".baml_bridge.cffi.v1.HostExceptionH\x00\x12\x1c\n\x12\x63ontract_violation\x18\x04 \x01(\tH\x00\x12\x18\n\x0e\x62ridge_failure\x18\x05 \x01(\tH\x00\x42\t\n\x07outcome\"|\n\rHostException\x12\x0f\n\x07message\x18\x01 \x01(\t\x12\x12\n\nclass_name\x18\x02 \x01(\t\x12\x10\n\x08language\x18\x03 \x01(\t\x12\x16\n\ttraceback\x18\x04 \x01(\tH\x00\x88\x01\x01\x12\x0e\n\x06handle\x18\x05 \x01(\x04\x42\x0c\n\n_traceback*j\n\tTraceMode\x12\x1a\n\x16TRACE_MODE_UNSPECIFIED\x10\x00\x12\x15\n\x11TRACE_MODE_HIDDEN\x10\x01\x12\x15\n\x11TRACE_MODE_TIMING\x10\x02\x12\x13\n\x0fTRACE_MODE_SPAN\x10\x03\x42\nH\x03Z\x06./cffib\x06proto3')

_globals = globals()
_builder.BuildMessageAndEnumDescriptors(DESCRIPTOR, _globals)
_builder.BuildTopDescriptorsAndMessages(DESCRIPTOR, 'baml_bridge.cffi.v1.baml_inbound_pb2', _globals)
if not _descriptor._USE_C_DESCRIPTORS:
  _globals['DESCRIPTOR']._loaded_options = None
  _globals['DESCRIPTOR']._serialized_options = b'H\003Z\006./cffi'
  _globals['_TRACEOPTIONS_METADATAENTRY']._loaded_options = None
  _globals['_TRACEOPTIONS_METADATAENTRY']._serialized_options = b'8\001'
  _globals['_TRACEMODE']._serialized_start=3016
  _globals['_TRACEMODE']._serialized_end=3122
  _globals['_INBOUNDVALUE']._serialized_start=181
  _globals['_INBOUNDVALUE']._serialized_end=915
  _globals['_INBOUNDLISTVALUE']._serialized_start=917
  _globals['_INBOUNDLISTVALUE']._serialized_end=986
  _globals['_INBOUNDMAPVALUE']._serialized_start=988
  _globals['_INBOUNDMAPVALUE']._serialized_end=1060
  _globals['_INBOUNDMAPENTRY']._serialized_start=1063
  _globals['_INBOUNDMAPENTRY']._serialized_end=1257
  _globals['_INBOUNDCLASSVALUE']._serialized_start=1259
  _globals['_INBOUNDCLASSVALUE']._serialized_end=1338
  _globals['_INBOUNDENUMVALUE']._serialized_start=1340
  _globals['_INBOUNDENUMVALUE']._serialized_end=1387
  _globals['_BAMLTYARG']._serialized_start=1389
  _globals['_BAMLTYARG']._serialized_end=1490
  _globals['_CALLFUNCTIONARGS']._serialized_start=1493
  _globals['_CALLFUNCTIONARGS']._serialized_end=1760
  _globals['_INVOCATIONOPTIONS']._serialized_start=1763
  _globals['_INVOCATIONOPTIONS']._serialized_end=1978
  _globals['_TRACESELECTION']._serialized_start=1980
  _globals['_TRACESELECTION']._serialized_end=2086
  _globals['_TRACEOPTIONS']._serialized_start=2089
  _globals['_TRACEOPTIONS']._serialized_end=2456
  _globals['_TRACEOPTIONS_METADATAENTRY']._serialized_start=2311
  _globals['_TRACEOPTIONS_METADATAENTRY']._serialized_end=2399
  _globals['_TRACEMETADATAVALUE']._serialized_start=2459
  _globals['_TRACEMETADATAVALUE']._serialized_end=2596
  _globals['_CALLACK']._serialized_start=2598
  _globals['_CALLACK']._serialized_end=2636
  _globals['_HOSTCALLCOMPLETION']._serialized_start=2639
  _globals['_HOSTCALLCOMPLETION']._serialized_end=2888
  _globals['_HOSTEXCEPTION']._serialized_start=2890
  _globals['_HOSTEXCEPTION']._serialized_end=3014
